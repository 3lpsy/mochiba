use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use reqwest::Client;
use uuid::Uuid;

use crate::{
    config::{AwsEc2DeployConfig, is_valid_ec2_id},
    ec2::{
        self, TAG_LEASE_KEY, TAG_MANAGED_BY_KEY, TAG_MANAGED_BY_VALUE, TAG_OWNER_KEY,
        describe_by_lease_params, describe_managed_params, run_instances_params,
        terminate_instances_params,
    },
    xml::{Ec2Instance, parse_describe_instances, parse_run_instances, parse_terminate_instances},
};

const HOURLY_WINDOW: Duration = Duration::from_secs(3_600);
pub(crate) const MAX_LIST_PAGES: usize = 50;
const TERMINATE_CHUNK_SIZE: usize = 100;

/// Thin native AWS EC2 `SigV4` REST JIT worker deployer with billing and ownership guardrails.
pub struct AwsEc2Deployer {
    config: AwsEc2DeployConfig,
    recent_launches: Mutex<VecDeque<(Instant, Uuid)>>,
}

impl AwsEc2Deployer {
    /// Validates configuration and constructs an `AwsEc2Deployer`.
    pub fn new(config: AwsEc2DeployConfig) -> Result<Self, DeployError> {
        config.validate()?;
        Ok(Self {
            config,
            recent_launches: Mutex::new(VecDeque::new()),
        })
    }

    fn ensure_hourly_launch_slot(&self, id: Uuid) -> Result<(), DeployError> {
        let mut guard = self
            .recent_launches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        while let Some((ts, _)) = guard.front() {
            if now.saturating_duration_since(*ts) >= HOURLY_WINDOW {
                guard.pop_front();
            } else {
                break;
            }
        }
        // Idempotent retries for the same lease ID do not consume a second slot.
        if guard.iter().any(|(_, existing)| *existing == id) {
            return Ok(());
        }
        if guard.len() >= usize::from(self.config.effective_max_hourly_guard()) {
            return Err(DeployError::Unavailable);
        }
        guard.push_back((now, id));
        Ok(())
    }

    async fn describe_all_pages<F>(
        &self,
        client: &Client,
        mut build_params: F,
    ) -> Result<Vec<Ec2Instance>, DeployError>
    where
        F: FnMut(Option<&str>) -> Vec<(String, String)>,
    {
        let mut instances = Vec::new();
        let mut seen_tokens = HashSet::new();
        let mut next_token: Option<String> = None;

        for _ in 0..MAX_LIST_PAGES {
            let params = build_params(next_token.as_deref());
            let body = ec2::post_action(client, &self.config, &params).await?;
            let page = parse_describe_instances(&body).map_err(|_| DeployError::Unavailable)?;
            instances.extend(page.instances);
            match page.next_token {
                None => return Ok(instances),
                Some(token) => {
                    if !seen_tokens.insert(token.clone()) {
                        return Err(DeployError::Unavailable);
                    }
                    next_token = Some(token);
                }
            }
        }

        // Fail closed when EC2 pagination stays truncated past the page cap.
        Err(DeployError::Unavailable)
    }
}

#[async_trait]
impl Backend for AwsEc2Deployer {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.config.validate()?;
        bootstrap.ensure_zero_secret()?;
        let cloud_config = bootstrap.cloud_config(id)?;
        let params = run_instances_params(&self.config, id, &cloud_config)?;

        // Build client, reload credentials, and sign before consuming hourly launch quota.
        let client = ec2::build_http_client(self.config.ca_file.as_deref()).await?;
        let prepared = ec2::prepare_post(&self.config, &params).await?;
        self.ensure_hourly_launch_slot(id)?;

        let body = ec2::send_prepared(&client, prepared).await?;
        let ids = parse_run_instances(&body).map_err(|_| DeployError::Unavailable)?;
        if ids.is_empty() || ids.iter().any(|item| !is_valid_ec2_id(item, "i-")) {
            return Err(DeployError::Unavailable);
        }
        Ok(())
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        self.config.validate()?;
        let client = ec2::build_http_client(self.config.ca_file.as_deref()).await?;
        let lease_str = id.to_string();
        let expected_name = Bootstrap::machine_name(id);
        let instances = self
            .describe_all_pages(&client, |token| {
                describe_by_lease_params(id, &self.config.owner_id, &self.config.subnet_id, token)
            })
            .await?;

        // Independently verify ownership tags, name, subnet, and canonical instance ID.
        for instance in &instances {
            if !is_owned_by_lease(instance, &lease_str, &expected_name, &self.config) {
                return Err(DeployError::Conflict);
            }
            if !is_valid_ec2_id(&instance.instance_id, "i-") {
                return Err(DeployError::Unavailable);
            }
        }

        if instances.is_empty() || instances.iter().all(|inst| inst.state == "terminated") {
            return Ok(());
        }

        let to_terminate: Vec<String> = instances
            .iter()
            .filter(|inst| !matches!(inst.state.as_str(), "terminated" | "shutting-down"))
            .map(|inst| inst.instance_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();

        for chunk in to_terminate.chunks(TERMINATE_CHUNK_SIZE) {
            let params = terminate_instances_params(chunk);
            let body = ec2::post_action(&client, &self.config, &params).await?;
            let _ = parse_terminate_instances(&body).map_err(|_| DeployError::Unavailable)?;
        }

        // Keep the lease slot charged until a follow-up reconcile observes all instances terminated.
        Err(DeployError::Unavailable)
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        self.config.validate()?;
        let client = ec2::build_http_client(self.config.ca_file.as_deref()).await?;
        let instances = self
            .describe_all_pages(&client, |token| {
                describe_managed_params(&self.config.owner_id, &self.config.subnet_id, token)
            })
            .await?;
        let mut lease_ids = BTreeSet::new();

        for instance in instances {
            if !is_active_managed_state(&instance.state)
                || !is_valid_ec2_id(&instance.instance_id, "i-")
                || instance.subnet_id != self.config.subnet_id
            {
                continue;
            }
            if instance.tags.get(TAG_MANAGED_BY_KEY).map(String::as_str)
                != Some(TAG_MANAGED_BY_VALUE)
                || instance.tags.get(TAG_OWNER_KEY).map(String::as_str)
                    != Some(self.config.owner_id.as_str())
            {
                continue;
            }
            if let Some(raw_lease) = instance.tags.get(TAG_LEASE_KEY)
                && let Ok(parsed) = Uuid::parse_str(raw_lease)
                && parsed.to_string() == *raw_lease
                && instance.tags.get("Name").map(String::as_str)
                    == Some(Bootstrap::machine_name(parsed).as_str())
            {
                lease_ids.insert(parsed);
            }
        }

        Ok(lease_ids.into_iter().collect())
    }
}

fn is_owned_by_lease(
    instance: &Ec2Instance,
    expected_lease: &str,
    expected_name: &str,
    config: &AwsEc2DeployConfig,
) -> bool {
    let is_subnet_ok = if instance.state == "terminated" {
        instance.subnet_id.is_empty() || instance.subnet_id == config.subnet_id
    } else {
        instance.subnet_id == config.subnet_id
    };
    is_subnet_ok
        && instance.tags.get(TAG_LEASE_KEY).map(String::as_str) == Some(expected_lease)
        && instance.tags.get(TAG_MANAGED_BY_KEY).map(String::as_str) == Some(TAG_MANAGED_BY_VALUE)
        && instance.tags.get(TAG_OWNER_KEY).map(String::as_str) == Some(config.owner_id.as_str())
        && instance.tags.get("Name").map(String::as_str) == Some(expected_name)
}

fn is_active_managed_state(state: &str) -> bool {
    matches!(state, "pending" | "running" | "stopping" | "stopped")
}
