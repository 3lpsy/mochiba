use crate::cron::{CronExpression, parse_timezone_offset_minutes};
use gatehouse_wire::{EnsureValid, RequestId, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowDefinition {
    pub name: String,
    pub source_session: SessionId,
    pub target: WorkflowTarget,
    pub steps: Vec<String>,
    pub schedule: Option<Schedule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkflowTarget {
    Thread,
    FreshSession,
    WorkerTemplate { template_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    #[serde(default)]
    pub start_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

impl Schedule {
    pub fn is_cron(&self) -> bool {
        self.cron.is_some()
    }

    pub fn is_valid(&self) -> bool {
        if let Some(expr) = &self.cron {
            if self.interval_seconds.is_some() || self.start_at > 253_402_300_799 {
                return false;
            }
            if CronExpression::parse(expr).is_err() {
                return false;
            }
            if let Some(tz) = &self.timezone
                && parse_timezone_offset_minutes(tz).is_err()
            {
                return false;
            }
            true
        } else {
            self.timezone.is_none()
                && self.start_at > 0
                && self.start_at <= 253_402_300_799
                && self
                    .interval_seconds
                    .is_none_or(|n| (60..=31_622_400).contains(&n))
        }
    }

    pub fn first_run_at(&self, now: u64) -> Option<u64> {
        if let Some(expr) = &self.cron {
            let parsed = CronExpression::parse(expr).ok()?;
            let tz = match &self.timezone {
                Some(raw) => parse_timezone_offset_minutes(raw).ok()?,
                None => 0,
            };
            let anchor = if self.start_at > now {
                self.start_at.saturating_sub(1)
            } else {
                now
            };
            parsed.next_after(anchor, tz)
        } else {
            (self.start_at > 0).then_some(self.start_at)
        }
    }

    pub fn next_after(&self, due: u64, now: u64) -> Option<u64> {
        if let Some(expr) = &self.cron {
            let parsed = CronExpression::parse(expr).ok()?;
            let tz = match &self.timezone {
                Some(raw) => parse_timezone_offset_minutes(raw).ok()?,
                None => 0,
            };
            return parsed.next_after(now.max(due), tz);
        }
        let interval = u64::from(self.interval_seconds?);
        if interval == 0 {
            return None;
        }
        due.checked_add(
            (now.saturating_sub(due) / interval)
                .checked_add(1)?
                .checked_mul(interval)?,
        )
    }
}

impl WorkflowDefinition {
    pub fn is_valid(&self) -> bool {
        self.source_session.ensure_valid().is_ok()
            && !self.name.trim().is_empty()
            && self.name.len() <= 100
            && !self.name.chars().any(char::is_control)
            && (1..=16).contains(&self.steps.len())
            && self
                .steps
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 8192 && !s.contains('\0'))
            && self.schedule.as_ref().is_none_or(Schedule::is_valid)
            && match &self.target {
                WorkflowTarget::WorkerTemplate { template_id } => {
                    (1..=128).contains(&template_id.len())
                        && template_id
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                }
                _ => true,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveWorkflow {
    pub revision: Option<u64>,
    pub definition: WorkflowDefinition,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: RequestId,
    pub revision: u64,
    pub definition: WorkflowDefinition,
    #[serde(default)]
    pub is_archived: bool,
    pub is_paused: bool,
    pub next_at: Option<u64>,
    pub active_run: Option<RequestId>,
    #[serde(default)]
    pub has_webhook: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowPage<T> {
    pub items: Vec<T>,
    pub next: Option<RequestId>,
}
