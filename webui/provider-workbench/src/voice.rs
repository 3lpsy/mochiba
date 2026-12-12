use gatehouse_wire::TurnId;
use serde::{Deserialize, Serialize};

pub const VOICE_PREFERENCES_STORAGE_KEY: &str = "mochiba.voice.preferences";

pub const MIN_VOICE_SPEED: f32 = 0.75;
pub const MAX_VOICE_SPEED: f32 = 2.0;
pub const DEFAULT_VOICE_SPEED: f32 = 1.0;

pub const MIN_VAD_THRESHOLD: f32 = 0.01;
pub const MAX_VAD_THRESHOLD: f32 = 0.20;
pub const DEFAULT_VAD_THRESHOLD: f32 = 0.035;

pub const MIN_SILENCE_TIMEOUT_MS: u32 = 600;
pub const MAX_SILENCE_TIMEOUT_MS: u32 = 3000;
pub const DEFAULT_SILENCE_TIMEOUT_MS: u32 = 1400;

pub const MIN_SPEECH_MS_LOWER: u32 = 150;
pub const MAX_SPEECH_MS_UPPER: u32 = 800;
pub const DEFAULT_MIN_SPEECH_MS: u32 = 280;

const MAX_PREF_VOICE_LEN: usize = 128;

const fn default_speed() -> f32 {
    DEFAULT_VOICE_SPEED
}

const fn default_vad_threshold() -> f32 {
    DEFAULT_VAD_THRESHOLD
}

const fn default_silence_timeout_ms() -> u32 {
    DEFAULT_SILENCE_TIMEOUT_MS
}

const fn default_min_speech_ms() -> u32 {
    DEFAULT_MIN_SPEECH_MS
}

const fn default_skip_code_blocks() -> bool {
    true
}

/// Persisted browser-local preferences for dictation and hands-free voice conversation.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct VoicePreferences {
    pub voice: Option<String>,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default = "default_vad_threshold")]
    pub vad_threshold: f32,
    #[serde(default = "default_silence_timeout_ms")]
    pub silence_timeout_ms: u32,
    #[serde(default = "default_min_speech_ms")]
    pub min_speech_ms: u32,
    #[serde(default = "default_skip_code_blocks")]
    pub skip_code_blocks: bool,
    #[serde(default)]
    pub auto_send_dictation: bool,
    #[serde(default)]
    pub push_to_talk: bool,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            voice: None,
            speed: DEFAULT_VOICE_SPEED,
            vad_threshold: DEFAULT_VAD_THRESHOLD,
            silence_timeout_ms: DEFAULT_SILENCE_TIMEOUT_MS,
            min_speech_ms: DEFAULT_MIN_SPEECH_MS,
            skip_code_blocks: true,
            auto_send_dictation: false,
            push_to_talk: false,
        }
    }
}

impl VoicePreferences {
    /// Returns a validated copy with all numeric bounds clamped and non-finite values reset.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.voice = self.voice.and_then(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > MAX_PREF_VOICE_LEN {
                None
            } else {
                Some(trimmed.to_owned())
            }
        });
        self.speed = clamp_finite(
            self.speed,
            MIN_VOICE_SPEED,
            MAX_VOICE_SPEED,
            DEFAULT_VOICE_SPEED,
        );
        self.vad_threshold = clamp_finite(
            self.vad_threshold,
            MIN_VAD_THRESHOLD,
            MAX_VAD_THRESHOLD,
            DEFAULT_VAD_THRESHOLD,
        );
        self.silence_timeout_ms = self
            .silence_timeout_ms
            .clamp(MIN_SILENCE_TIMEOUT_MS, MAX_SILENCE_TIMEOUT_MS);
        self.min_speech_ms = self
            .min_speech_ms
            .clamp(MIN_SPEECH_MS_LOWER, MAX_SPEECH_MS_UPPER);
        self
    }

    /// Restores all fields to their default values.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Parses and sanitizes preferences from JSON, falling back to defaults on invalid input.
    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str::<Self>(raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    /// Loads preferences from browser `localStorage`, returning defaults outside a browser.
    pub fn load() -> Self {
        storage()
            .and_then(|store| store.get_item(VOICE_PREFERENCES_STORAGE_KEY).ok().flatten())
            .map_or_else(Self::default, |raw| Self::from_json(&raw))
    }

    /// Persists sanitized preferences into browser `localStorage`.
    pub fn save(&self) {
        let cleaned = self.clone().sanitized();
        if let (Some(store), Ok(json)) = (storage(), serde_json::to_string(&cleaned)) {
            let _ = store.set_item(VOICE_PREFERENCES_STORAGE_KEY, &json);
        }
    }
}

/// Completed assistant reply text assembled from a session transcript turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletedAssistantReply {
    pub turn_id: TurnId,
    pub sequence: u64,
    pub is_success: bool,
    pub text: String,
}

/// Latest transcript outcome published per session for hands-free voice conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VoiceTurnOutcome {
    Completed(CompletedAssistantReply),
    Rejected { turn_id: TurnId, reason: String },
    Failed { sequence: u64, message: String },
}

fn clamp_finite(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip_preserves_valid_preferences() {
        let prefs = VoicePreferences {
            voice: Some("af_heart".into()),
            speed: 1.25,
            vad_threshold: 0.05,
            silence_timeout_ms: 1800,
            min_speech_ms: 350,
            skip_code_blocks: false,
            auto_send_dictation: true,
            push_to_talk: true,
        };
        let json = serde_json::to_string(&prefs).expect("serialize");
        let parsed = VoicePreferences::from_json(&json);
        assert_eq!(parsed, prefs);
    }

    #[test]
    fn partial_json_uses_safe_defaults() {
        let parsed = VoicePreferences::from_json(r#"{"speed": 1.5}"#);
        assert_eq!(parsed.voice, None);
        assert!((parsed.speed - 1.5).abs() < f32::EPSILON);
        assert!((parsed.vad_threshold - DEFAULT_VAD_THRESHOLD).abs() < f32::EPSILON);
        assert_eq!(parsed.silence_timeout_ms, DEFAULT_SILENCE_TIMEOUT_MS);
        assert_eq!(parsed.min_speech_ms, DEFAULT_MIN_SPEECH_MS);
        assert!(parsed.skip_code_blocks);
        assert!(!parsed.auto_send_dictation);
        assert!(!parsed.push_to_talk);
    }

    #[test]
    fn sanitize_clamps_out_of_range_and_non_finite_values() {
        let low = VoicePreferences {
            voice: Some("   ".into()),
            speed: 0.1,
            vad_threshold: -5.0,
            silence_timeout_ms: 100,
            min_speech_ms: 10,
            ..VoicePreferences::default()
        }
        .sanitized();
        assert_eq!(low.voice, None);
        assert!((low.speed - MIN_VOICE_SPEED).abs() < f32::EPSILON);
        assert!((low.vad_threshold - MIN_VAD_THRESHOLD).abs() < f32::EPSILON);
        assert_eq!(low.silence_timeout_ms, MIN_SILENCE_TIMEOUT_MS);
        assert_eq!(low.min_speech_ms, MIN_SPEECH_MS_LOWER);

        let high = VoicePreferences {
            voice: Some("x".repeat(MAX_PREF_VOICE_LEN + 1)),
            speed: f32::NAN,
            vad_threshold: f32::INFINITY,
            silence_timeout_ms: 90_000,
            min_speech_ms: 5000,
            ..VoicePreferences::default()
        }
        .sanitized();
        assert_eq!(high.voice, None);
        assert!((high.speed - DEFAULT_VOICE_SPEED).abs() < f32::EPSILON);
        assert!((high.vad_threshold - DEFAULT_VAD_THRESHOLD).abs() < f32::EPSILON);
        assert_eq!(high.silence_timeout_ms, MAX_SILENCE_TIMEOUT_MS);
        assert_eq!(high.min_speech_ms, MAX_SPEECH_MS_UPPER);
    }

    #[test]
    fn reset_restores_defaults() {
        let mut prefs = VoicePreferences {
            voice: Some("am_adam".into()),
            speed: 1.8,
            push_to_talk: true,
            ..VoicePreferences::default()
        };
        prefs.reset();
        assert_eq!(prefs, VoicePreferences::default());
    }
}
