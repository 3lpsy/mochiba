use crate::{DEFAULT_TTS_VOICE, SpeechError};
use gatehouse_wire::{MAX_TTS_VOICES, is_valid_voice_name};
use std::net::{Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

pub(crate) fn parse_endpoint(raw: &str, allow_loopback: bool) -> Result<Url, SpeechError> {
    let endpoint = Url::parse(raw).map_err(|_| SpeechError::Configuration)?;
    let scheme_ok = match endpoint.scheme() {
        "https" => endpoint.has_host(),
        "http" => allow_loopback && is_loopback_host(&endpoint),
        _ => false,
    };
    if !scheme_ok
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(SpeechError::Configuration);
    }
    Ok(endpoint)
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip == Ipv6Addr::LOCALHOST,
        None => false,
    }
}

pub(crate) fn parse_model(model: &str) -> Result<String, SpeechError> {
    if model.is_empty()
        || model.len() > 128
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
    {
        return Err(SpeechError::Configuration);
    }
    Ok(model.to_owned())
}

pub(crate) fn parse_voices(
    voices_csv: Option<&str>,
    default_voice: Option<&str>,
) -> Result<(Vec<String>, String), SpeechError> {
    let default = match default_voice {
        Some(voice) => {
            let trimmed = voice.trim();
            if !is_valid_voice_name(trimmed) {
                return Err(SpeechError::Configuration);
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    match (voices_csv, default) {
        (Some(csv), maybe_default) => {
            let mut voices = Vec::new();
            for entry in csv.split(',') {
                let voice = entry.trim();
                if !is_valid_voice_name(voice) {
                    return Err(SpeechError::Configuration);
                }
                if !voices.iter().any(|existing| existing == voice) {
                    voices.push(voice.to_owned());
                }
                if voices.len() > MAX_TTS_VOICES {
                    return Err(SpeechError::Configuration);
                }
            }
            if voices.is_empty() {
                return Err(SpeechError::Configuration);
            }
            let resolved_default = match maybe_default {
                Some(def) => {
                    if !voices.iter().any(|v| v == &def) {
                        return Err(SpeechError::Configuration);
                    }
                    def
                }
                None => voices[0].clone(),
            };
            Ok((voices, resolved_default))
        }
        (None, Some(def)) => Ok((vec![def.clone()], def)),
        (None, None) => Ok((
            vec![DEFAULT_TTS_VOICE.to_owned()],
            DEFAULT_TTS_VOICE.to_owned(),
        )),
    }
}
