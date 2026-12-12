use std::collections::{BTreeSet, VecDeque};

use gatehouse_wire::{EgressPlacement, EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol};

pub const MAX_VISIBLE_EVENTS: usize = 1_000;
pub const MAX_PAUSED_BUFFER: usize = 500;
const MAX_SEEN_IDS: usize = 2_048;

/// Verdict filter chip selection in the live egress monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VerdictFilter {
    Denied,
    Injected,
    Prompted,
    Allowed,
    Scrubbed,
    GitSsh,
    LeakBlocked,
}

impl VerdictFilter {
    pub const ALL: [Self; 7] = [
        Self::Denied,
        Self::Injected,
        Self::Prompted,
        Self::Allowed,
        Self::Scrubbed,
        Self::GitSsh,
        Self::LeakBlocked,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Denied => "Denied",
            Self::Injected => "Injected",
            Self::Prompted => "Prompted",
            Self::Allowed => "Allowed",
            Self::Scrubbed => "Scrubbed",
            Self::GitSsh => "Git SSH",
            Self::LeakBlocked => "Leak Blocked",
        }
    }

    pub const fn is_decision_match(self, decision: EgressTrafficDecision) -> bool {
        match self {
            Self::Denied => matches!(
                decision,
                EgressTrafficDecision::Denied | EgressTrafficDecision::GitSshDenied
            ),
            Self::Injected => matches!(decision, EgressTrafficDecision::Injected),
            Self::Prompted => matches!(decision, EgressTrafficDecision::Prompted),
            Self::Allowed => matches!(decision, EgressTrafficDecision::Allowed),
            Self::Scrubbed => matches!(decision, EgressTrafficDecision::Scrubbed),
            Self::GitSsh => matches!(
                decision,
                EgressTrafficDecision::GitSshSigned | EgressTrafficDecision::GitSshDenied
            ),
            Self::LeakBlocked => {
                matches!(decision, EgressTrafficDecision::PlaceholderLeakBlocked)
            }
        }
    }
}

/// Protocol filter selection in the live egress monitor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ProtocolFilter {
    #[default]
    All,
    Https,
    Http,
    Ws,
    Socks5,
    GitSsh,
}

impl ProtocolFilter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Https,
        Self::Http,
        Self::Ws,
        Self::Socks5,
        Self::GitSsh,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Https => "https",
            Self::Http => "http",
            Self::Ws => "ws",
            Self::Socks5 => "socks5",
            Self::GitSsh => "git_ssh",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All protocols",
            Self::Https => "HTTPS",
            Self::Http => "HTTP",
            Self::Ws => "WS / WSS",
            Self::Socks5 => "SOCKS5",
            Self::GitSsh => "Git SSH",
        }
    }

    pub fn from_id(value: &str) -> Self {
        match value {
            "https" => Self::Https,
            "http" => Self::Http,
            "ws" => Self::Ws,
            "socks5" => Self::Socks5,
            "git_ssh" => Self::GitSsh,
            _ => Self::All,
        }
    }

    pub const fn is_protocol_match(self, protocol: ServiceProtocol) -> bool {
        match self {
            Self::All => true,
            Self::Https => matches!(protocol, ServiceProtocol::Https),
            Self::Http => matches!(protocol, ServiceProtocol::Http),
            Self::Ws => matches!(protocol, ServiceProtocol::Ws | ServiceProtocol::Wss),
            Self::Socks5 => matches!(protocol, ServiceProtocol::Socks5),
            Self::GitSsh => matches!(protocol, ServiceProtocol::GitSsh),
        }
    }
}

/// Active filter state preserved across tab switches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrafficFilter {
    pub search: String,
    pub verdicts: BTreeSet<VerdictFilter>,
    pub protocol: ProtocolFilter,
    pub session_query: String,
    pub placement: Option<EgressPlacement>,
}

impl TrafficFilter {
    pub fn is_empty(&self) -> bool {
        self.search.trim().is_empty()
            && self.verdicts.is_empty()
            && self.protocol == ProtocolFilter::All
            && self.session_query.trim().is_empty()
            && self.placement.is_none()
    }

    pub fn is_match(&self, event: &EgressTrafficEvent) -> bool {
        if !self.protocol.is_protocol_match(event.protocol) {
            return false;
        }
        if !self.verdicts.is_empty()
            && !self
                .verdicts
                .iter()
                .any(|verdict| verdict.is_decision_match(event.decision))
        {
            return false;
        }
        if let Some(placement) = self.placement
            && event.placement != placement
        {
            return false;
        }
        let session_q = self.session_query.trim().to_ascii_lowercase();
        if !session_q.is_empty()
            && !event
                .session_id
                .to_string()
                .to_ascii_lowercase()
                .contains(&session_q)
        {
            return false;
        }
        let q = self.search.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        event.host.to_ascii_lowercase().contains(&q)
            || event
                .path
                .as_deref()
                .is_some_and(|p| p.to_ascii_lowercase().contains(&q))
            || event
                .matched_rule_label
                .as_deref()
                .is_some_and(|label| label.to_ascii_lowercase().contains(&q))
            || event
                .matched_rule_id
                .as_deref()
                .is_some_and(|id| id.to_ascii_lowercase().contains(&q))
            || event
                .credential_slot
                .as_deref()
                .is_some_and(|slot| slot.to_ascii_lowercase().contains(&q))
            || event
                .ssh_user
                .as_deref()
                .is_some_and(|user| user.to_ascii_lowercase().contains(&q))
            || event
                .reason
                .as_deref()
                .is_some_and(|reason| reason.to_ascii_lowercase().contains(&q))
    }
}

/// Live counters displayed in the always-visible summary bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrafficSummary {
    pub allowed: u64,
    pub injected: u64,
    pub denied: u64,
    pub prompted: u64,
    pub scrubbed: u64,
    pub leak_blocked: u64,
    pub git_ssh_signed: u64,
}

impl TrafficSummary {
    pub fn from_events<'a>(events: impl IntoIterator<Item = &'a EgressTrafficEvent>) -> Self {
        let mut summary = Self::default();
        for event in events {
            match event.decision {
                EgressTrafficDecision::Allowed => summary.allowed += 1,
                EgressTrafficDecision::Injected => summary.injected += 1,
                EgressTrafficDecision::Denied | EgressTrafficDecision::GitSshDenied => {
                    summary.denied += 1;
                }
                EgressTrafficDecision::Prompted => summary.prompted += 1,
                EgressTrafficDecision::Scrubbed => summary.scrubbed += 1,
                EgressTrafficDecision::PlaceholderLeakBlocked => summary.leak_blocked += 1,
                EgressTrafficDecision::GitSshSigned => summary.git_ssh_signed += 1,
            }
        }
        summary
    }

    pub const fn count_for(self, verdict: VerdictFilter) -> u64 {
        match verdict {
            VerdictFilter::Allowed => self.allowed,
            VerdictFilter::Injected => self.injected,
            VerdictFilter::Denied => self.denied,
            VerdictFilter::Prompted => self.prompted,
            VerdictFilter::Scrubbed => self.scrubbed,
            VerdictFilter::LeakBlocked => self.leak_blocked,
            VerdictFilter::GitSsh => self.git_ssh_signed,
        }
    }
}

/// Bounded live traffic feed supporting Pause/Freeze buffering and deduplication.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrafficRing {
    pub events: VecDeque<EgressTrafficEvent>,
    pub paused_buffer: VecDeque<EgressTrafficEvent>,
    pub is_paused: bool,
    pub last_event_id: Option<String>,
    seen_ids: VecDeque<String>,
}

impl TrafficRing {
    pub fn push_incoming(&mut self, event: EgressTrafficEvent) {
        if self.seen_ids.iter().any(|id| id == &event.event_id) {
            return;
        }
        self.last_event_id = Some(event.event_id.clone());
        self.seen_ids.push_back(event.event_id.clone());
        while self.seen_ids.len() > MAX_SEEN_IDS {
            self.seen_ids.pop_front();
        }
        if self.is_paused {
            self.paused_buffer.push_back(event);
            while self.paused_buffer.len() > MAX_PAUSED_BUFFER {
                self.paused_buffer.pop_front();
            }
        } else {
            self.events.push_front(event);
            while self.events.len() > MAX_VISIBLE_EVENTS {
                self.events.pop_back();
            }
        }
    }

    /// Toggles pause/freeze; resuming flushes buffered events in arrival order.
    pub fn set_paused(&mut self, paused: bool) {
        self.is_paused = paused;
        if !paused {
            while let Some(event) = self.paused_buffer.pop_front() {
                self.events.push_front(event);
                while self.events.len() > MAX_VISIBLE_EVENTS {
                    self.events.pop_back();
                }
            }
        }
    }

    pub fn buffered_count(&self) -> usize {
        self.paused_buffer.len()
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.paused_buffer.clear();
    }

    /// Resets the ring buffer, cursor, and deduplication cache for a new stream scope.
    pub fn reset(&mut self) {
        self.events.clear();
        self.paused_buffer.clear();
        self.seen_ids.clear();
        self.last_event_id = None;
        self.is_paused = false;
    }
}
