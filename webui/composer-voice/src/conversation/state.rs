use super::types::{ConversationEffect, ConversationEvent, ConversationState};
use crate::audio::AudioMode;
use gatehouse_wire::TurnId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AfterPlayback {
    ReturnToListening,
    ReturnToThinking,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MachineConfig {
    pub is_push_to_talk: bool,
    pub is_skip_code_blocks: bool,
    pub is_tts_available: bool,
}

#[derive(Clone, Debug)]
pub struct ConversationMachine {
    pub state: ConversationState,
    pub run_generation: u64,
    pub playback_generation: u64,
    pub status_line: String,
    pub active_turn: Option<TurnId>,
    pub last_seen_sequence: u64,
    pub last_announced_request: Option<String>,
    pub speech_chunks: Vec<String>,
    pub current_chunk: usize,
    pub config: MachineConfig,
    pub is_muted: bool,
    pub(super) after_playback: AfterPlayback,
}

impl ConversationMachine {
    pub fn new(
        is_push_to_talk: bool,
        is_skip_code_blocks: bool,
        is_tts_available: bool,
        initial_sequence: u64,
    ) -> Self {
        Self {
            state: ConversationState::Idle,
            run_generation: 0,
            playback_generation: 0,
            status_line: String::new(),
            active_turn: None,
            last_seen_sequence: initial_sequence,
            last_announced_request: None,
            speech_chunks: Vec::new(),
            current_chunk: 0,
            config: MachineConfig {
                is_push_to_talk,
                is_skip_code_blocks,
                is_tts_available,
            },
            is_muted: false,
            after_playback: AfterPlayback::ReturnToListening,
        }
    }

    /// Updates live preference flags and returns a mode update if listening mode changed.
    pub fn sync_preferences(
        &mut self,
        is_push_to_talk: bool,
        is_skip_code_blocks: bool,
        is_tts_available: bool,
    ) -> Option<ConversationEffect> {
        let ptt_changed = self.config.is_push_to_talk != is_push_to_talk;
        self.config = MachineConfig {
            is_push_to_talk,
            is_skip_code_blocks,
            is_tts_available,
        };
        if ptt_changed && self.state == ConversationState::Listening {
            self.listening_label().clone_into(&mut self.status_line);
            return Some(ConversationEffect::SetAudioMode(self.listen_mode()));
        }
        None
    }

    pub fn apply(&mut self, event: ConversationEvent) -> Vec<ConversationEffect> {
        match event {
            ConversationEvent::Start | ConversationEvent::Retry => self.start_listening(),
            ConversationEvent::SpeechStarted => self.on_speech_started(),
            ConversationEvent::SpeechDiscarded => self.on_speech_discarded(),
            ConversationEvent::InterimTranscript(text) => self.on_interim(&text),
            ConversationEvent::ClipReady(clip) => self.on_clip_ready(clip),
            ConversationEvent::TranscriptReady { generation, text } => {
                self.on_transcript_ready(generation, &text)
            }
            ConversationEvent::TranscribeFailed {
                generation,
                message,
            } if generation == self.run_generation
                && self.state == ConversationState::Transcribing =>
            {
                self.enter_error(message)
            }
            ConversationEvent::SubmissionResult { generation, result } => {
                self.on_submission_result(generation, result)
            }
            ConversationEvent::TurnOutcome(outcome) => self.on_turn_outcome(outcome),
            ConversationEvent::ApprovalPending { request_key } => {
                self.on_approval_pending(request_key)
            }
            ConversationEvent::PlaybackChunkFinished {
                playback_generation,
            } => self.on_playback_finished(playback_generation),
            ConversationEvent::PlaybackFailed {
                playback_generation,
                message,
            } if playback_generation == self.playback_generation
                && self.state == ConversationState::Speaking =>
            {
                self.enter_error(message)
            }
            ConversationEvent::BargeIn
                if self.state == ConversationState::Speaking && !self.is_muted =>
            {
                self.cancel_to_listening()
            }
            ConversationEvent::Interrupt if self.state.is_interruptible() => {
                self.cancel_to_listening()
            }
            ConversationEvent::ToggleMute => self.on_toggle_mute(),
            ConversationEvent::PushToTalkDown => self.on_ptt_down(),
            ConversationEvent::PushToTalkUp
                if self.config.is_push_to_talk
                    && self.state == ConversationState::CapturingSpeech =>
            {
                vec![ConversationEffect::CommitPushToTalkCapture]
            }
            ConversationEvent::EngineError(msg) => self.enter_error(msg),
            ConversationEvent::Stop => self.on_stop(),
            _ => Vec::new(),
        }
    }

    pub(super) const fn listen_mode(&self) -> AudioMode {
        if self.is_muted {
            AudioMode::Muted
        } else if self.config.is_push_to_talk {
            AudioMode::PushToTalkIdle
        } else {
            AudioMode::Listening
        }
    }

    pub(super) const fn listening_label(&self) -> &'static str {
        if self.is_muted {
            "Muted"
        } else if self.config.is_push_to_talk {
            "Hold Space or Push to talk"
        } else {
            "Listening"
        }
    }

    fn start_listening(&mut self) -> Vec<ConversationEffect> {
        self.cancel_in_flight();
        self.is_muted = false;
        self.state = ConversationState::Listening;
        self.status_line = self.listening_label().to_owned();
        vec![
            ConversationEffect::StartAudio,
            ConversationEffect::SetAudioMode(self.listen_mode()),
        ]
    }

    fn cancel_to_listening(&mut self) -> Vec<ConversationEffect> {
        self.cancel_in_flight();
        let mut effects = vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::CancelCapture,
        ];
        effects.extend(self.return_to_idle_listening(self.listening_label()));
        effects
    }

    pub(super) fn return_to_idle_listening(&mut self, status: &str) -> Vec<ConversationEffect> {
        self.state = if self.is_muted {
            ConversationState::Muted
        } else {
            ConversationState::Listening
        };
        status.clone_into(&mut self.status_line);
        vec![ConversationEffect::SetAudioMode(self.listen_mode())]
    }

    pub(super) fn cancel_in_flight(&mut self) {
        self.run_generation = self.run_generation.wrapping_add(1);
        self.playback_generation = self.playback_generation.wrapping_add(1);
        self.active_turn = None;
        self.last_announced_request = None;
        self.speech_chunks.clear();
        self.current_chunk = 0;
        self.after_playback = AfterPlayback::ReturnToListening;
    }
}
