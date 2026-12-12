use super::state::ConversationMachine;
use super::types::{ConversationEffect, ConversationState};
use crate::audio::AudioMode;
use gatehouse_wire::{TurnId, VoiceClip};

const MAX_PREVIEW_CHARS: usize = 72;

impl ConversationMachine {
    pub(super) fn on_speech_started(&mut self) -> Vec<ConversationEffect> {
        if matches!(
            self.state,
            ConversationState::Listening | ConversationState::CapturingSpeech
        ) {
            self.state = ConversationState::CapturingSpeech;
            if self.status_line == self.listening_label() || self.status_line.is_empty() {
                self.status_line = "Listening...".into();
            }
        }
        Vec::new()
    }

    pub(super) fn on_speech_discarded(&mut self) -> Vec<ConversationEffect> {
        if matches!(
            self.state,
            ConversationState::Listening | ConversationState::CapturingSpeech
        ) {
            self.state = ConversationState::Listening;
            self.status_line = self.listening_label().to_owned();
        }
        Vec::new()
    }

    pub(super) fn on_interim(&mut self, text: &str) -> Vec<ConversationEffect> {
        let trimmed = text.trim();
        if !trimmed.is_empty()
            && matches!(
                self.state,
                ConversationState::Listening | ConversationState::CapturingSpeech
            )
        {
            self.state = ConversationState::CapturingSpeech;
            self.status_line = truncate_preview(trimmed);
        }
        Vec::new()
    }

    pub(super) fn on_clip_ready(&mut self, clip: VoiceClip) -> Vec<ConversationEffect> {
        if !matches!(
            self.state,
            ConversationState::Listening | ConversationState::CapturingSpeech
        ) {
            return Vec::new();
        }
        self.run_generation = self.run_generation.wrapping_add(1);
        self.state = ConversationState::Transcribing;
        self.status_line = "Transcribing...".into();
        vec![
            ConversationEffect::SetAudioMode(AudioMode::Paused),
            ConversationEffect::TranscribeClip {
                generation: self.run_generation,
                clip,
            },
        ]
    }

    pub(super) fn on_transcript_ready(
        &mut self,
        generation: u64,
        text: &str,
    ) -> Vec<ConversationEffect> {
        let is_valid = if generation == 0 {
            matches!(
                self.state,
                ConversationState::Listening | ConversationState::CapturingSpeech
            )
        } else {
            generation == self.run_generation && self.state == ConversationState::Transcribing
        };
        if !is_valid {
            return Vec::new();
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return self.return_to_idle_listening("No speech detected");
        }
        // Allocate TurnId synchronously so stale outcomes from prior turns cannot match during submit.
        let turn_id = TurnId::new();
        self.run_generation = self.run_generation.wrapping_add(1);
        self.active_turn = Some(turn_id);
        self.last_announced_request = None;
        self.state = ConversationState::Thinking;
        self.status_line = format!("Sending: {}", truncate_preview(trimmed));
        vec![
            ConversationEffect::SetAudioMode(AudioMode::Paused),
            ConversationEffect::SubmitTurn {
                generation: self.run_generation,
                turn_id,
                text: trimmed.to_owned(),
            },
        ]
    }

    pub(super) fn on_submission_result(
        &mut self,
        generation: u64,
        result: Result<TurnId, String>,
    ) -> Vec<ConversationEffect> {
        if generation != self.run_generation || self.state != ConversationState::Thinking {
            return Vec::new();
        }
        match result {
            Ok(turn_id) => {
                self.active_turn = Some(turn_id);
                self.status_line = "Thinking...".into();
                Vec::new()
            }
            Err(reason) => self.enter_error(reason),
        }
    }
}

fn truncate_preview(text: &str) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}
