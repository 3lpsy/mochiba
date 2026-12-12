use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile};
use gatehouse_wire::AssetFetchStatus;

use super::status::{asset_kind_tag, refresh_policy_tag};

#[component]
pub fn ProfileSkills(client: Client, mut value: Signal<Profile>) -> Element {
    let mut skills = use_resource(move || {
        let client = client.clone();
        async move { client.skills().await }
    });
    rsx! {
        h3 { "Skills & catalog assets" }
        p { "Enabled catalog items are verified by Gatehouse and installed into new sessions." }
        match &*skills.read_unchecked() {
            Some(Ok(rows)) => rsx! {
                if rows.is_empty() { p { "No skills in Gatehouse yet." } }
                for row in rows {
                    label { class: "check choice-row", key: "{row.id}",
                        input {
                            r#type: "checkbox",
                            checked: value.read().skill_ids.contains(&row.id),
                            disabled: !row.value.definition.enabled && !value.read().skill_ids.contains(&row.id),
                            onchange: {
                                let id = row.id.clone();
                                move |event| {
                                    if event.checked() {
                                        value.write().skill_ids.insert(id.clone());
                                    } else {
                                        value.write().skill_ids.remove(&id);
                                    }
                                }
                            },
                        }
                        span { "{row.value.definition.name}" }
                        small { class: "asset-meta-line",
                            span { "{asset_kind_tag(row.value.definition.kind)}" }
                            if row.value.definition.source.is_remote() {
                                span { class: "asset-mode-tag", "{refresh_policy_tag(row.value.definition.refresh_policy)}" }
                            } else {
                                span { "Static" }
                            }
                            if let AssetFetchStatus::Failed { code, .. } = &row.value.last_fetch_status {
                                span { class: "asset-status-error", "Fetch failed: {code}" }
                            }
                            if !row.value.definition.enabled {
                                span { "Disabled in catalog" }
                            }
                        }
                    }
                }
            },
            Some(Err(error)) => rsx! {
                mochiba_webui_settings_core::shared::Notice { message: error.to_string() }
                button { r#type: "button", onclick: move |_| skills.restart(), "Retry" }
            },
            None => rsx! { p { "Loading skills…" } },
        }
        a { href: "/settings/skills", "Manage skill catalog" }
    }
}
