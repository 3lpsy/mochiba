use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Document, Machine, Profile};
use gatehouse_wire::{ApprovalPolicy, HarnessKind, ProfileId};

pub type Catalogs = Resource<Result<(Vec<Document<Profile>>, Vec<Document<Machine>>), ApiError>>;
#[derive(Clone, Copy)]
pub struct LaunchConfiguration {
    pub catalogs: Catalogs,
    pub revision: Signal<u32>,
    pub scope: Signal<Option<(ProfileId, HarnessKind)>>,
    pub is_default_unavailable: Signal<bool>,
}

pub fn use_launch_configuration(
    client: Client,
    is_visible: bool,
    mut profile_id: Signal<String>,
    mut is_profile_explicit: Signal<bool>,
    mut harness: Signal<String>,
    credentials: Signal<Vec<crate::credential_picker::Binding>>,
    mut approval_policy: Signal<Option<ApprovalPolicy>>,
) -> LaunchConfiguration {
    let mut default_profile = use_signal(|| None::<ProfileId>);
    let mut default_unavailable = use_signal(|| false);
    let mut catalog_revision = use_signal(|| 0_u32);
    let mut was_visible = use_signal(|| is_visible);
    let mut hydrated_profile_checked = use_signal(|| false);
    use_effect(use_reactive!(|(is_visible)| {
        if is_visible && !*was_visible.peek() {
            let next = (*catalog_revision.peek()).wrapping_add(1);
            catalog_revision.set(next);
        }
        was_visible.set(is_visible);
    }));
    let catalog_client = client;
    let catalogs = use_resource(move || {
        let _ = catalog_revision();
        let client = catalog_client.clone();
        async move {
            let preferred = client.my_preferences().await?;
            let profiles = client
                .catalog_all::<gatehouse_webui_api::Profile>("profiles")
                .await?;
            let machines = client
                .catalog_all::<gatehouse_webui_api::Machine>("machines")
                .await?;
            default_profile.set(preferred.effective_default_profile_id);
            default_unavailable.set(preferred.is_default_unavailable);
            Ok::<_, gatehouse_webui_api::ApiError>((profiles, machines))
        }
    });
    let mut credential_scope = use_signal(|| None);
    use_effect(move || {
        if !*hydrated_profile_checked.peek()
            && let Some(Ok((profiles, _))) = catalogs.read().as_ref()
        {
            hydrated_profile_checked.set(true);
            let current = profile_id.peek().clone();
            if !current.is_empty()
                && !profiles
                    .iter()
                    .any(|row| row.id == current && row.value.enabled)
            {
                // Silently reset deleted/unavailable persisted profile IDs to defaults.
                is_profile_explicit.set(false);
                profile_id.set(String::new());
            }
        }
        if !is_profile_explicit()
            && let Some(default) = default_profile()
            && profile_id.peek().as_str() != default.to_string()
        {
            profile_id.set(default.to_string());
        }
        let current_profile = catalogs
            .read()
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|(profiles, _)| {
                profiles
                    .iter()
                    .find(|row| row.id == profile_id())
                    .or_else(|| {
                        profile_id()
                            .is_empty()
                            .then(|| profiles.iter().find(|row| row.value.enabled))
                            .flatten()
                    })
                    .map(|row| row.value.clone())
            });
        if let Some(profile) = current_profile {
            if approval_policy
                .peek()
                .is_some_and(|policy| !profile.approval_policies.contains(&policy))
            {
                approval_policy.set(None);
            }
            if profile_id.peek().as_str() != profile.id.to_string() {
                profile_id.set(profile.id.to_string());
            }
            let selected = harness().parse::<HarnessKind>().ok();
            let chosen = selected
                .filter(|value| profile.harnesses.contains(value))
                .or_else(|| profile.harnesses.first().copied());
            if let Some(chosen) = chosen {
                if selected != Some(chosen) {
                    harness.set(chosen.to_string());
                }
                let scope = Some((profile.id, chosen));
                if *credential_scope.peek() != scope {
                    credential_scope.set(scope);
                    let mut credentials = credentials;
                    credentials.set(Vec::new());
                }
            }
        }
    });
    LaunchConfiguration {
        catalogs,
        revision: catalog_revision,
        scope: credential_scope,
        is_default_unavailable: default_unavailable,
    }
}
