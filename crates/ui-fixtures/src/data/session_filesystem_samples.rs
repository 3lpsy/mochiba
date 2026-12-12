//! Synthetic sample file contents and unified diffs for filesystem UI fixtures.

pub const SAMPLE_CARGO_TOML: &str = r#"[workspace]
resolver = "2"
members = [
    "crates/apiclient",
    "crates/server",
    "crates/wire",
]

[workspace.package]
version = "0.1.3"
edition = "2024"
license = "MIT"

[workspace.lints.rust]
unsafe_code = "deny"
"#;

pub const SAMPLE_CLIENT_RS: &str = r#"//! Typed HTTP transport client for workspace API calls.

use std::time::Duration;

/// Retrying JSON transport with bounded backoff.
pub struct ApiClient {
    base_url: String,
    timeout: Duration,
    max_retries: u8,
}

impl ApiClient {
    /// Creates a client targeting `base_url` with sensible defaults.
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            timeout: Duration::from_secs(15),
            max_retries: 3,
        }
    }

    /// Computes exponential retry delay capped at 2 seconds.
    pub fn retry_delay(&self, attempt: u8) -> Duration {
        let shift = u32::from(attempt.min(self.max_retries));
        let millis = 125_u64.saturating_mul(1_u64 << shift);
        Duration::from_millis(millis.min(2_000))
    }

    /// Returns the full request URL for a relative API path.
    pub fn endpoint(&self, path: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        format!("{base}/{path}", path = path.trim_start_matches('/'))
    }
}
"#;

pub const SAMPLE_AUTH_RS: &str = r"//! Session sign-in and identity state helpers for the web UI.

/// Current browser authentication state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthBanner {
    SignedOut,
    Reconnecting { retry_after_secs: u16 },
    Ready { operator: String },
}

/// Maps HTTP status codes to a user-facing banner state.
pub fn classify_auth_status(status: u16, operator: Option<String>) -> AuthBanner {
    match status {
        200 => match operator {
            Some(name) if !name.trim().is_empty() => AuthBanner::Ready { operator: name },
            _ => AuthBanner::SignedOut,
        },
        401 | 403 => AuthBanner::SignedOut,
        503 => AuthBanner::Reconnecting {
            retry_after_secs: 5,
        },
        _ => AuthBanner::Reconnecting {
            retry_after_secs: 15,
        },
    }
}
";

pub const SAMPLE_AUTH_DIFF: &str = r"diff --git a/webui/app/src/auth.rs b/webui/app/src/auth.rs
index 4b9c1a2..9e4f801 100644
--- a/webui/app/src/auth.rs
+++ b/webui/app/src/auth.rs
@@ -3,18 +3,22 @@
 /// Current browser authentication state.
 #[derive(Debug, Clone, PartialEq, Eq)]
 pub enum AuthBanner {
     SignedOut,
-    Offline,
+    Reconnecting { retry_after_secs: u16 },
     Ready { operator: String },
 }
 
 /// Maps HTTP status codes to a user-facing banner state.
 pub fn classify_auth_status(status: u16, operator: Option<String>) -> AuthBanner {
     match status {
-        200 => AuthBanner::Ready {
-            operator: operator.unwrap_or_default(),
+        200 => match operator {
+            Some(name) if !name.trim().is_empty() => AuthBanner::Ready { operator: name },
+            _ => AuthBanner::SignedOut,
         },
         401 | 403 => AuthBanner::SignedOut,
-        _ => AuthBanner::Offline,
+        503 => AuthBanner::Reconnecting {
+            retry_after_secs: 5,
+        },
+        _ => AuthBanner::Reconnecting {
+            retry_after_secs: 15,
+        },
     }
 }
";

pub const SAMPLE_CLIENT_DIFF: &str = r"diff --git a/crates/apiclient/src/client.rs b/crates/apiclient/src/client.rs
index 21a7d30..8c52b91 100644
--- a/crates/apiclient/src/client.rs
+++ b/crates/apiclient/src/client.rs
@@ -11,14 +11,22 @@ pub struct ApiClient {
 impl ApiClient {
     /// Creates a client targeting `base_url` with sensible defaults.
     pub fn new(base_url: impl Into<String>) -> Self {
         Self {
             base_url: base_url.into(),
-            timeout: Duration::from_secs(30),
-            max_retries: 2,
+            timeout: Duration::from_secs(15),
+            max_retries: 3,
         }
     }
 
+    /// Computes exponential retry delay capped at 2 seconds.
+    pub fn retry_delay(&self, attempt: u8) -> Duration {
+        let shift = u32::from(attempt.min(self.max_retries));
+        let millis = 125_u64.saturating_mul(1_u64 << shift);
+        Duration::from_millis(millis.min(2_000))
+    }
+
     /// Returns the full request URL for a relative API path.
     pub fn endpoint(&self, path: &str) -> String {
         let base = self.base_url.trim_end_matches('/');
";
