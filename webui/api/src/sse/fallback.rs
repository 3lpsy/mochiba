/// Backoff schedule in milliseconds for SSE reconnect attempts.
const BACKOFF_SCHEDULE_MS: [u32; 5] = [1_000, 2_000, 4_000, 8_000, 15_000];

/// Current live-push vs REST-fallback transport mode for one browser view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StreamMode {
    #[default]
    Connecting,
    Live,
    FallbackPolling {
        consecutive_errors: u32,
        next_retry_ms: u32,
    },
}

impl StreamMode {
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Live)
    }

    pub const fn is_fallback(self) -> bool {
        matches!(self, Self::FallbackPolling { .. })
    }

    /// Transport errors from `EventSource` stay silent so REST fallback classifies real HTTP codes.
    pub const fn is_transport_error_visible(self) -> bool {
        false
    }
}

/// Computes the capped exponential backoff delay for the `attempt`-th consecutive error (1-based).
pub fn backoff_ms(attempt: u32) -> u32 {
    let idx = usize::try_from(attempt.saturating_sub(1)).unwrap_or(BACKOFF_SCHEDULE_MS.len() - 1);
    BACKOFF_SCHEDULE_MS[idx.min(BACKOFF_SCHEDULE_MS.len() - 1)]
}

/// Stateful SSE reconnect tracker preserving consecutive error counts across retry attempts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamFallback {
    mode: StreamMode,
    consecutive_errors: u32,
    elapsed_fallback_ms: u32,
}

impl Default for StreamFallback {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamFallback {
    pub const fn new() -> Self {
        Self {
            mode: StreamMode::Connecting,
            consecutive_errors: 0,
            elapsed_fallback_ms: 0,
        }
    }

    pub const fn mode(self) -> StreamMode {
        self.mode
    }

    pub const fn is_live(self) -> bool {
        self.mode.is_live()
    }

    pub const fn is_fallback(self) -> bool {
        self.mode.is_fallback()
    }

    /// Marks the SSE connection open and resets the reconnect backoff.
    pub fn on_open(&mut self) {
        self.consecutive_errors = 0;
        self.elapsed_fallback_ms = 0;
        self.mode = StreamMode::Live;
    }

    /// Records a transport disconnect and enters fallback polling with capped backoff.
    pub fn on_error(&mut self) -> u32 {
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        let next_retry_ms = backoff_ms(self.consecutive_errors);
        self.elapsed_fallback_ms = 0;
        self.mode = StreamMode::FallbackPolling {
            consecutive_errors: self.consecutive_errors,
            next_retry_ms,
        };
        next_retry_ms
    }

    /// Transitions to `Connecting` for a retry without clearing accumulated backoff attempts.
    pub fn begin_reconnect(&mut self) {
        self.elapsed_fallback_ms = 0;
        self.mode = StreamMode::Connecting;
    }

    /// Advances the fallback clock by `step_ms` and reports whether SSE should retry now.
    pub fn is_retry_due(&mut self, step_ms: u32) -> bool {
        match self.mode {
            StreamMode::FallbackPolling { next_retry_ms, .. } => {
                self.elapsed_fallback_ms = self.elapsed_fallback_ms.saturating_add(step_ms);
                self.elapsed_fallback_ms >= next_retry_ms
            }
            StreamMode::Connecting | StreamMode::Live => false,
        }
    }

    /// Resets state to initial connecting mode, e.g. after re-authentication completes.
    pub fn reset(&mut self) {
        self.consecutive_errors = 0;
        self.elapsed_fallback_ms = 0;
        self.mode = StreamMode::Connecting;
    }
}
