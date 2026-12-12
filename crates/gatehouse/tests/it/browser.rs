#![cfg(target_os = "linux")]
// Keep each ordered browser journey readable as one sequence of assertions.
#![allow(clippy::too_many_lines)]
#[path = "browser/mod.rs"]
mod harness;

macro_rules! journey {
    ($name:ident, $kind:ident) => {
        #[tokio::test]
        #[ignore = "requires built web assets, matched Chrome/driver and local mock-provider tools"]
        async fn $name() {
            harness::run(harness::Journey::$kind)
                .await
                .expect(stringify!($name));
        }
    };
}
journey!(
    full_browser_journey_with_real_mtls_worker_and_mock_providers,
    Full
);
journey!(runtime_inventory_and_explanations, Runtimes);
journey!(personal_workflow_settings_and_run_history, Workflows);
journey!(account_use_grants, AccountUse);
journey!(clipboard_permissions_and_stop, Controls);
journey!(workspace_scoped_git_secrets, GitSecrets);
journey!(network_policies_and_tunnels, Networking);
journey!(persistent_and_scratch_workspace_lifecycle, Workspaces);
journey!(retained_native_agent_switching, Switch);
journey!(workbench_and_optional_real_editor, Workbench);

macro_rules! rum_journey {
    ($name:ident, $mode:ident) => {
        #[tokio::test]
        #[ignore = "requires built production and Rust bridge assets, matched Chrome/driver and credential-free execution"]
        async fn $name() {
            harness::run_rum(harness::RumMode::$mode)
                .await
                .expect(stringify!($name));
        }
    };
}
rum_journey!(
    rum_sdk_session_privacy_revocation_and_tls_refusal,
    Untrusted
);
rum_journey!(
    rum_sdk_resource_response_backend_and_trusted_otlp_join,
    Trusted
);
rum_journey!(
    rum_genuine_rust_error_callsite_identity_and_revocation,
    RustBridge
);
