use gatehouse_webui_api::{TerminalChunk, TerminalOutput};

/// Lifecycle phase of a terminal buffer after applying an SSE state frame or REST page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TerminalPhase {
    Running,
    Reading,
    Closed,
}

impl TerminalPhase {
    fn from_flags(is_running: bool, is_closed: bool) -> Self {
        if is_closed {
            Self::Closed
        } else if is_running {
            Self::Running
        } else {
            Self::Reading
        }
    }
}

/// Summary of state transitions after applying terminal output or state frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TerminalStateUpdate {
    pub phase: TerminalPhase,
    pub is_dirty: bool,
    pub has_output_gap: bool,
    pub needs_catchup: bool,
}

impl TerminalStateUpdate {
    pub(crate) const fn is_running(self) -> bool {
        matches!(self.phase, TerminalPhase::Running)
    }

    pub(crate) const fn is_closed(self) -> bool {
        matches!(self.phase, TerminalPhase::Closed)
    }
}

/// Applies one incremental PTY chunk while preserving sequence monotonicity.
pub(crate) fn apply_terminal_chunk(
    after: &mut u64,
    parser: &mut vt100::Parser,
    has_output_gap: &mut bool,
    chunk: &TerminalChunk,
) -> bool {
    if chunk.sequence <= *after {
        return false;
    }
    if *after == 0 && chunk.sequence > 1 {
        *has_output_gap = true;
    }
    parser.process(&chunk.bytes);
    *after = chunk.sequence;
    true
}

/// Applies a `terminal_state` SSE frame without advancing past unfetched output chunks.
pub(crate) fn apply_terminal_state(
    after: &mut u64,
    has_output_gap: &mut bool,
    is_running: bool,
    is_closed: bool,
    next: u64,
    history_lost: bool,
) -> TerminalStateUpdate {
    let needs_catchup = if history_lost {
        *has_output_gap = true;
        if next > *after {
            *after = next;
        }
        false
    } else {
        // Keep cursor at received chunks so missing sequences can be fetched via REST catch-up.
        next > *after
    };
    TerminalStateUpdate {
        phase: TerminalPhase::from_flags(is_running, is_closed),
        is_dirty: false,
        has_output_gap: *has_output_gap,
        needs_catchup,
    }
}

/// Applies a full REST `TerminalOutput` page (initial restore or fallback catch-up).
pub(crate) fn apply_terminal_output(
    after: &mut u64,
    parser: &mut vt100::Parser,
    has_output_gap: &mut bool,
    output: &TerminalOutput,
) -> TerminalStateUpdate {
    if output.history_lost
        || (*after == 0
            && output
                .chunks
                .first()
                .map_or(output.next > 0, |chunk| chunk.sequence > 1))
    {
        *has_output_gap = true;
    }
    let mut is_dirty = false;
    for chunk in &output.chunks {
        if apply_terminal_chunk(after, parser, has_output_gap, chunk) {
            is_dirty = true;
        }
    }
    if output.next > *after {
        *after = output.next;
    }
    TerminalStateUpdate {
        phase: TerminalPhase::from_flags(output.is_running, output.is_closed),
        is_dirty,
        has_output_gap: *has_output_gap,
        needs_catchup: false,
    }
}
