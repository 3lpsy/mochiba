use super::state::{AfterPlayback, ConversationMachine};
use super::types::{ConversationEffect, ConversationState};
use crate::audio::AudioMode;
use gatehouse_wire::{SpeechTextOptions, chunk_for_speech};
use mochiba_webui_provider_workbench::VoiceTurnOutcome;

pub(super) const APPROVAL_CUE: &str = "Approval needed on screen.";
const FAILED_TURN_CUE: &str = "The turn failed.";

impl ConversationMachine {
    pub(super) fn on_approval_pending(&mut self, request_key: String) -> Vec<ConversationEffect> {
        if self.state != ConversationState::Thinking
            || self.last_announced_request.as_deref() == Some(request_key.as_str())
        {
            return Vec::new();
        }
        self.last_announced_request = Some(request_key);
        if self.config.is_tts_available && !self.is_muted {
            self.after_playback = AfterPlayback::ReturnToThinking;
            return self.begin_speaking(vec![APPROVAL_CUE.to_owned()], APPROVAL_CUE);
        }
        APPROVAL_CUE.clone_into(&mut self.status_line);
        Vec::new()
    }

    pub(super) fn on_turn_outcome(&mut self, outcome: VoiceTurnOutcome) -> Vec<ConversationEffect> {
        let is_waiting = self.state == ConversationState::Thinking
            || (self.state == ConversationState::Speaking
                && self.after_playback == AfterPlayback::ReturnToThinking);
        if !is_waiting {
            return Vec::new();
        }
        match outcome {
            VoiceTurnOutcome::Completed(reply) => {
                if self.active_turn != Some(reply.turn_id)
                    || reply.sequence <= self.last_seen_sequence
                {
                    return Vec::new();
                }
                self.last_seen_sequence = reply.sequence;
                self.active_turn = None;
                self.last_announced_request = None;
                self.after_playback = AfterPlayback::ReturnToListening;
                let chunks = chunk_for_speech(
                    &reply.text,
                    SpeechTextOptions {
                        skip_code_blocks: self.config.is_skip_code_blocks,
                        ..SpeechTextOptions::default()
                    },
                );
                if chunks.is_empty() {
                    if !reply.is_success && self.config.is_tts_available && !self.is_muted {
                        return self
                            .begin_speaking(vec![FAILED_TURN_CUE.to_owned()], FAILED_TURN_CUE);
                    }
                    return self.return_to_idle_listening(if reply.is_success {
                        "Turn complete"
                    } else {
                        FAILED_TURN_CUE
                    });
                }
                if self.config.is_tts_available && !self.is_muted {
                    let status = format!("Speaking 1/{}", chunks.len());
                    return self.begin_speaking(chunks, &status);
                }
                self.return_to_idle_listening("Turn complete")
            }
            VoiceTurnOutcome::Rejected { turn_id, reason } if self.active_turn == Some(turn_id) => {
                self.enter_error(reason)
            }
            VoiceTurnOutcome::Failed { sequence, message }
                if sequence > self.last_seen_sequence =>
            {
                self.last_seen_sequence = sequence;
                self.enter_error(message)
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn begin_speaking(
        &mut self,
        chunks: Vec<String>,
        status: &str,
    ) -> Vec<ConversationEffect> {
        self.playback_generation = self.playback_generation.wrapping_add(1);
        let generation = self.playback_generation;
        let total = chunks.len();
        let first = chunks[0].clone();
        let prefetch = chunks.get(1).cloned();
        self.speech_chunks = chunks;
        self.current_chunk = 0;
        self.state = ConversationState::Speaking;
        status.clone_into(&mut self.status_line);
        let mut effects = vec![
            ConversationEffect::SetAudioMode(AudioMode::Speaking),
            ConversationEffect::SpeakChunk {
                playback_generation: generation,
                index: 0,
                total,
                text: first,
            },
        ];
        if let Some(text) = prefetch {
            effects.push(ConversationEffect::PrefetchChunk {
                playback_generation: generation,
                index: 1,
                text,
            });
        }
        effects
    }

    pub(super) fn on_playback_finished(
        &mut self,
        playback_generation: u64,
    ) -> Vec<ConversationEffect> {
        if playback_generation != self.playback_generation
            || self.state != ConversationState::Speaking
        {
            return Vec::new();
        }
        self.current_chunk += 1;
        if self.current_chunk < self.speech_chunks.len() {
            let total = self.speech_chunks.len();
            let text = self.speech_chunks[self.current_chunk].clone();
            self.status_line = format!("Speaking {}/{total}", self.current_chunk + 1);
            let mut effects = vec![ConversationEffect::SpeakChunk {
                playback_generation,
                index: self.current_chunk,
                total,
                text,
            }];
            if let Some(next) = self.speech_chunks.get(self.current_chunk + 1).cloned() {
                effects.push(ConversationEffect::PrefetchChunk {
                    playback_generation,
                    index: self.current_chunk + 1,
                    text: next,
                });
            }
            return effects;
        }
        self.speech_chunks.clear();
        self.current_chunk = 0;
        if self.after_playback == AfterPlayback::ReturnToThinking {
            self.after_playback = AfterPlayback::ReturnToListening;
            self.state = ConversationState::Thinking;
            APPROVAL_CUE.clone_into(&mut self.status_line);
            return vec![ConversationEffect::SetAudioMode(AudioMode::Paused)];
        }
        self.return_to_idle_listening(self.listening_label())
    }

    pub(super) fn on_toggle_mute(&mut self) -> Vec<ConversationEffect> {
        if matches!(
            self.state,
            ConversationState::Idle | ConversationState::Error(_)
        ) {
            return Vec::new();
        }
        self.is_muted = !self.is_muted;
        self.cancel_in_flight();
        if self.is_muted {
            self.state = ConversationState::Muted;
            "Muted".clone_into(&mut self.status_line);
            vec![
                ConversationEffect::StopPlayback,
                ConversationEffect::SetAudioMode(AudioMode::Muted),
            ]
        } else {
            self.return_to_idle_listening(self.listening_label())
        }
    }

    pub(super) fn on_ptt_down(&mut self) -> Vec<ConversationEffect> {
        if !self.config.is_push_to_talk || self.is_muted {
            return Vec::new();
        }
        let mut effects = Vec::new();
        if self.state == ConversationState::Speaking {
            self.cancel_in_flight();
            effects.push(ConversationEffect::StopPlayback);
        } else if self.state != ConversationState::Listening {
            return effects;
        }
        self.state = ConversationState::CapturingSpeech;
        "Listening...".clone_into(&mut self.status_line);
        effects.push(ConversationEffect::StartPushToTalkCapture);
        effects
    }

    pub(super) fn enter_error(&mut self, message: String) -> Vec<ConversationEffect> {
        self.cancel_in_flight();
        self.status_line.clone_from(&message);
        self.state = ConversationState::Error(message);
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::StopAudio,
        ]
    }

    pub(super) fn on_stop(&mut self) -> Vec<ConversationEffect> {
        self.cancel_in_flight();
        self.is_muted = false;
        self.state = ConversationState::Idle;
        self.status_line.clear();
        vec![
            ConversationEffect::StopPlayback,
            ConversationEffect::StopAudio,
        ]
    }
}
