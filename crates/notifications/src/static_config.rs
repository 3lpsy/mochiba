use crate::requests;
use gatehouse_trace_context::{Operation, note_host, note_status, operation_result};
use gatehouse_wire::{
    ActorId, NotificationAuthMode, NotificationDestinationKind, NotificationDestinationRecord,
    NotificationDestinationSource, NotificationRule, SessionNotification,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid notification configuration")]
    Invalid,
    #[error("notification delivery failed")]
    Delivery,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    destinations: BTreeMap<String, Destination>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Destination {
    url: Url,
    #[serde(default)]
    shared: bool,
    #[serde(default)]
    users: BTreeSet<ActorId>,
    bearer_file: Option<PathBuf>,
}

pub struct Notifications {
    destinations: BTreeMap<String, Destination>,
    client: reqwest::Client,
}

impl Notifications {
    pub fn load(file: &Path) -> Result<Self, Error> {
        let data = std::fs::read_to_string(file).map_err(|_| Error::Invalid)?;
        let config: Configuration = toml::from_str(&data).map_err(|_| Error::Invalid)?;
        for (name, dest) in &config.destinations {
            let url = &dest.url;
            if name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                || url.scheme() != "https"
                || !url.has_host()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
                || dest.bearer_file.as_ref().is_some_and(|p| !p.is_absolute())
                || (!dest.shared && dest.users.is_empty())
            {
                return Err(Error::Invalid);
            }
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| Error::Invalid)?;
        Ok(Self {
            destinations: config.destinations,
            client,
        })
    }

    pub fn available(&self, owner: ActorId) -> Vec<String> {
        self.destinations
            .iter()
            .filter(|(_, d)| d.shared || d.users.contains(&owner))
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn is_available(&self, owner: ActorId, name: &str) -> bool {
        self.destination(owner, name).is_ok()
    }

    pub fn is_destination_configured(&self, name: &str) -> bool {
        self.destinations.contains_key(name)
    }

    pub fn static_records(
        &self,
        owner: ActorId,
        is_admin: bool,
    ) -> Vec<NotificationDestinationRecord> {
        self.destinations
            .iter()
            .filter(|(_, d)| is_admin || d.shared || d.users.contains(&owner))
            .map(|(id, d)| NotificationDestinationRecord {
                id: id.clone(),
                label: id.clone(),
                kind: NotificationDestinationKind::Webhook,
                url: if is_admin {
                    d.url.to_string()
                } else {
                    redact_url_path(&d.url)
                },
                owner_id: None,
                shared: d.shared,
                users: if is_admin {
                    d.users.clone()
                } else {
                    BTreeSet::new()
                },
                enabled: true,
                credential_id: None,
                auth_mode: if d.bearer_file.is_some() {
                    NotificationAuthMode::Bearer
                } else {
                    NotificationAuthMode::None
                },
                default_headers: BTreeMap::new(),
                revision: None,
                source: NotificationDestinationSource::Static,
                read_only: true,
                has_credential: d.bearer_file.is_some(),
            })
            .collect()
    }

    pub fn validate_rule(&self, owner: ActorId, rule: &NotificationRule) -> Result<(), Error> {
        self.destination(owner, &rule.destination)?;
        if rule.events.is_empty() {
            return Err(Error::Invalid);
        }
        requests::validate(&rule.request)
    }

    fn destination(&self, owner: ActorId, name: &str) -> Result<&Destination, Error> {
        self.destinations
            .get(name)
            .filter(|dest| dest.shared || dest.users.contains(&owner))
            .ok_or(Error::Invalid)
    }

    pub async fn send(
        &self,
        owner: ActorId,
        rule: &NotificationRule,
        event: SessionNotification,
    ) -> Result<(), Error> {
        operation_result(Operation::WebhookSend, self.send_traced(owner, rule, event)).await
    }

    async fn send_traced(
        &self,
        owner: ActorId,
        rule: &NotificationRule,
        event: SessionNotification,
    ) -> Result<(), Error> {
        let destination = self.destination(owner, &rule.destination)?;
        let mut req = requests::build(&self.client, &destination.url, &rule.request, event)?;
        if let Some(path) = &destination.bearer_file {
            use tokio::io::AsyncReadExt;
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|_| Error::Delivery)?;
            let mut token = zeroize::Zeroizing::new(String::new());
            file.take(8193)
                .read_to_string(&mut token)
                .await
                .map_err(|_| Error::Delivery)?;
            let value = token.trim_end_matches(['\r', '\n']);
            if value.is_empty()
                || token.len() > 8192
                || !value.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(Error::Delivery);
            }
            req = req.bearer_auth(value);
        }
        note_host(&destination.url);
        let response = req.send().await.map_err(|_| Error::Delivery)?;
        note_status(response.status().as_u16());
        if response.status().is_success() {
            Ok(())
        } else {
            Err(Error::Delivery)
        }
    }
}

pub fn redact_url_path(url: &Url) -> String {
    let host = url.host_str().unwrap_or("hidden");
    match url.port() {
        Some(port) => format!("{}://{host}:{port}/***", url.scheme()),
        None => format!("{}://{host}/***", url.scheme()),
    }
}
