//! Pure-Rust Web Push helpers: VAPID key decoding, endpoint fingerprinting, and device labeling.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PermissionState {
    Default,
    Granted,
    Denied,
    Unsupported,
    InsecureContext,
}

impl PermissionState {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Default => "Not requested",
            Self::Granted => "Allowed",
            Self::Denied => "Blocked in browser",
            Self::Unsupported => "Unsupported in this browser",
            Self::InsecureContext => "Requires HTTPS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrowserPushStatus {
    pub(crate) supported: bool,
    pub(crate) permission: PermissionState,
    pub(crate) current_fingerprint: Option<String>,
}

/// Computes the 16-hex-char SHA-256 prefix matching the server's `endpoint_fingerprint`.
pub(crate) fn endpoint_fingerprint(endpoint: &str) -> String {
    let digest = Sha256::digest(endpoint.as_bytes());
    hex::encode(&digest[..8])
}

/// Decodes a URL-safe base64 VAPID uncompressed P-256 public key (65 bytes).
pub(crate) fn decode_vapid_public_key(b64: &str) -> Result<Vec<u8>, String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(b64.trim())
        .map_err(|_| "Server returned an invalid VAPID public key.".to_owned())?;
    if bytes.len() != 65 || bytes[0] != 0x04 {
        return Err("Server returned a malformed VAPID public key.".to_owned());
    }
    Ok(bytes)
}

pub(crate) fn label_from_user_agent(ua: &str) -> String {
    let browser = if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Chrome/") || ua.contains("Chromium/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "Browser"
    };
    let os = if ua.contains("iPhone") || ua.contains("iPad") {
        "iOS"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS X") {
        "macOS"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    if os.is_empty() {
        browser.to_owned()
    } else {
        format!("{browser} on {os}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_is_16_lowercase_hex_chars() {
        let fp = endpoint_fingerprint("https://fcm.googleapis.com/fcm/send/sample-token");
        assert_eq!(fp.len(), 16);
        assert!(
            fp.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn user_agent_label_detects_browser_and_os() {
        assert_eq!(
            label_from_user_agent(
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/132.0.0.0 Safari/537.36"
            ),
            "Chrome on Linux"
        );
        assert_eq!(
            label_from_user_agent(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Safari/604.1"
            ),
            "Safari on iOS"
        );
    }
}
