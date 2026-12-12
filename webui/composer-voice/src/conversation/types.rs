use crate::audio::AudioMode;
use gatehouse_wire::{TurnId, VoiceClip};
use mochiba_webui_provider_workbench::VoiceTurnOutcome;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversationState {
    Idle,
    Listening,
    CapturingSpeech,
    Transcribing,
    Thinking,
    Speaking,
    Muted,
    Error(String),
}

impl ConversationState {
    pub const fn badge_label(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Listening => "Listening",
            Self::CapturingSpeech => "Speaking",
            Self::Transcribing => "Transcribing",
            Self::Thinking => "Thinking",
            Self::Speaking => "Responding",
            Self::Muted => "Muted",
            Self::Error(_) => "Error",
        }
    }

    pub const fn is_interruptible(&self) -> bool {
        matches!(
            self,
            Self::Speaking | Self::Thinking | Self::Transcribing | Self::CapturingSpeech
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversationEvent {
    Start,
    SpeechStarted,
    SpeechDiscarded,
    InterimTranscript(String),
    ClipReady(VoiceClip),
    TranscriptReady {
        generation: u64,
        text: String,
    },
    TranscribeFailed {
        generation: u64,
        message: String,
    },
    SubmissionResult {
        generation: u64,
        result: Result<TurnId, String>,
    },
    TurnOutcome(VoiceTurnOutcome),
    ApprovalPending {
        request_key: String,
    },
    PlaybackChunkFinished {
        playback_generation: u64,
    },
    PlaybackFailed {
        playback_generation: u64,
        message: String,
    },
    BargeIn,
    Interrupt,
    ToggleMute,
    PushToTalkDown,
    PushToTalkUp,
    EngineError(String),
    Retry,
    Stop,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConversationEffect {
    StartAudio,
    StopAudio,
    CancelCapture,
    SetAudioMode(AudioMode),
    StartPushToTalkCapture,
    CommitPushToTalkCapture,
    TranscribeClip {
        generation: u64,
        clip: VoiceClip,
    },
    SubmitTurn {
        generation: u64,
        turn_id: TurnId,
        text: String,
    },
    SpeakChunk {
        playback_generation: u64,
        index: usize,
        total: usize,
        text: String,
    },
    PrefetchChunk {
        playback_generation: u64,
        index: usize,
        text: String,
    },
    StopPlayback,
}

/// Request sent from `VoiceConversationBar` to `Composer` to submit a spoken turn.
pub struct VoiceSubmitRequest {
    pub turn_id: TurnId,
    pub text: String,
    pub respond: Box<dyn FnOnce(Result<TurnId, String>)>,
}
