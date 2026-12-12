use dioxus::prelude::*;
use gatehouse_webui_api::{Client, LeaseRequest};
use gatehouse_wire::{CredentialPurpose, HarnessKind, ProfileId, SessionId};

#[derive(Clone, PartialEq, Eq)]
pub struct Binding {
    pub credential_id: String,
    pub environment_name: String,
    pub recipient: String,
}
impl Binding {
    pub fn lease(&self, session_id: SessionId) -> LeaseRequest {
        LeaseRequest {
            credential_id: self.credential_id.clone(),
            session_id,
            environment_name: self.environment_name.clone(),
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: self.recipient.clone(),
            ttl_seconds: 300,
        }
    }
}
#[component]
pub fn CredentialPicker(
    client: Client,
    refresh: Signal<u32>,
    profile: Option<ProfileId>,
    harness: String,
    mut selected: Signal<Vec<Binding>>,
) -> Element {
    let credentials = use_resource(move || {
        let _ = refresh();
        let client = client.clone();
        async move { client.credentials().await }
    });
    let harness = harness.parse::<HarnessKind>().ok();
    let available = credentials
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|records| available_bindings(records, profile, harness))
        .unwrap_or_default();
    rsx! { details { class: "credential-picker",
        summary { "Credentials ({selected.read().len()})" }
        match credentials.read().as_ref() {
            None => rsx! { p { "Loading available credentials…" } },
            Some(Err(error)) => rsx! { p { class: "error", "{error}" } },
            Some(Ok(records)) => rsx! {
                p { "Choose additional credentials. Select an account above for AI access." }
                for (label, binding) in &available {
                    CredentialOption { label: label.clone(), binding: binding.clone(), selected }
                }
                for binding in selected().into_iter().filter(|binding| !available.iter().any(|(_, available)| available == binding)) {
                    CredentialOption { label: format!("{} · unavailable, uncheck to remove", records.iter().find(|record| record.metadata.id == binding.credential_id).map_or("Credential", |record| record.metadata.label.as_str())), binding, selected }
                }
                if available.is_empty() { p { "No credentials available. Add one in Settings or ask an administrator for access." } }
            },
        }
    } }
}
#[component]
fn CredentialOption(
    label: String,
    binding: Binding,
    mut selected: Signal<Vec<Binding>>,
) -> Element {
    let checked = selected.read().contains(&binding);
    let display = format!(
        "{label} · {} · {}",
        binding.environment_name, binding.recipient
    );
    rsx! { label { input { r#type: "checkbox", checked, disabled: !checked && selected.read().len() >= 8, onchange: move |event| {
        if event.checked() { selected.write().retain(|item| item.environment_name != binding.environment_name); selected.write().push(binding.clone()); }
        else { selected.write().retain(|item| item != &binding); }
    } } "{display}" } }
}

fn available_bindings(
    records: &[gatehouse_webui_api::CredentialRecord],
    profile: Option<ProfileId>,
    harness: Option<HarnessKind>,
) -> Vec<(String, Binding)> {
    let mut bindings = Vec::new();
    for record in records.iter().filter(|record| {
        record.metadata.is_active
            && record.metadata.ai.is_none()
            && profile.is_some_and(|id| record.metadata.allowed_profiles.contains(&id))
            && harness.is_some_and(|kind| record.metadata.allowed_harnesses.contains(&kind))
    }) {
        for name in &record.metadata.allowed_environment_names {
            for delivery in record
                .metadata
                .allowed_deliveries
                .iter()
                .filter(|delivery| delivery.purpose == CredentialPurpose::HarnessEnvironment)
            {
                bindings.push((
                    record.metadata.label.clone(),
                    Binding {
                        credential_id: record.metadata.id.clone(),
                        environment_name: name.clone(),
                        recipient: delivery.recipient.clone(),
                    },
                ));
            }
        }
    }
    bindings
}
