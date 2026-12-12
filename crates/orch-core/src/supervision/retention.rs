use gatehouse_wire::{CommandId, SessionId};

use super::model::{RetentionPolicy, SupervisionSnapshot};

impl SupervisionSnapshot {
    pub(crate) fn is_session_retired(&self, session_id: SessionId) -> bool {
        self.retired_sessions.contains_key(&session_id)
            || self
                .retired_session_floor
                .is_some_and(|floor| session_id <= floor)
    }

    pub(crate) fn is_start_key_below_floor(&self, key: CommandId) -> bool {
        self.start_receipt_floor.is_some_and(|floor| key <= floor)
    }

    /// Enforce TTL and cardinality bounds while advancing monotonic `UUIDv7` floors on eviction.
    pub(crate) fn prune(&mut self, policy: &RetentionPolicy, now_unix_seconds: u64) {
        self.prune_retired_sessions(policy, now_unix_seconds);
        self.prune_start_receipts(policy, now_unix_seconds);
    }

    fn prune_retired_sessions(&mut self, policy: &RetentionPolicy, now_unix_seconds: u64) {
        if let Some(floor) = self.retired_session_floor {
            self.retired_sessions.retain(|id, _| *id > floor);
        }
        let expired = self
            .retired_sessions
            .iter()
            .filter_map(|(id, retired_at)| {
                (now_unix_seconds.saturating_sub(*retired_at) >= policy.retired_session_ttl_seconds)
                    .then_some(*id)
            })
            .collect::<Vec<_>>();
        for id in expired {
            self.retired_sessions.remove(&id);
            self.advance_retired_floor(id);
        }
        if let Some(floor) = self.retired_session_floor {
            self.retired_sessions.retain(|id, _| *id > floor);
        }
        while self.retired_sessions.len() > policy.max_retired_sessions {
            if let Some((id, _)) = self.retired_sessions.pop_first() {
                self.advance_retired_floor(id);
            }
        }
    }

    fn prune_start_receipts(&mut self, policy: &RetentionPolicy, now_unix_seconds: u64) {
        // Active sessions must keep their receipts so live idempotent retries still replay.
        let inactive_below_floor = self
            .start_receipt_floor
            .map(|floor| {
                self.start_receipts
                    .iter()
                    .filter_map(|(key, receipt)| {
                        (*key <= floor && !self.active_sessions.contains_key(&receipt.session_id))
                            .then_some(*key)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for key in inactive_below_floor {
            self.start_receipts.remove(&key);
        }

        let expired_inactive = self
            .start_receipts
            .iter()
            .filter_map(|(key, receipt)| {
                let is_inactive = !self.active_sessions.contains_key(&receipt.session_id);
                let is_expired = now_unix_seconds.saturating_sub(receipt.recorded_at_unix_seconds)
                    >= policy.start_receipt_ttl_seconds;
                (is_inactive && is_expired).then_some(*key)
            })
            .collect::<Vec<_>>();
        for key in expired_inactive {
            self.start_receipts.remove(&key);
            self.advance_start_floor(key);
        }

        if let Some(floor) = self.start_receipt_floor {
            let covered = self
                .start_receipts
                .iter()
                .filter_map(|(key, receipt)| {
                    (*key <= floor && !self.active_sessions.contains_key(&receipt.session_id))
                        .then_some(*key)
                })
                .collect::<Vec<_>>();
            for key in covered {
                self.start_receipts.remove(&key);
            }
        }

        while self.start_receipts.len() > policy.max_start_receipts {
            let next_inactive = self.start_receipts.iter().find_map(|(key, receipt)| {
                (!self.active_sessions.contains_key(&receipt.session_id)).then_some(*key)
            });
            let Some(key) = next_inactive else {
                break;
            };
            self.start_receipts.remove(&key);
            self.advance_start_floor(key);
        }
    }

    fn advance_retired_floor(&mut self, evicted: SessionId) {
        self.retired_session_floor = Some(
            self.retired_session_floor
                .map_or(evicted, |floor| floor.max(evicted)),
        );
    }

    fn advance_start_floor(&mut self, evicted: CommandId) {
        self.start_receipt_floor = Some(
            self.start_receipt_floor
                .map_or(evicted, |floor| floor.max(evicted)),
        );
    }
}
