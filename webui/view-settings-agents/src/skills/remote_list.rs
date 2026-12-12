use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::AssetKind;
use mochiba_webui_settings_core::navigation::Route;

use super::catalog::CatalogRow;
use super::status::short_sha256;

/// Compact section listing non-skill remote catalog assets on Settings -> Assets.
#[component]
pub(crate) fn RemoteCatalogAssets(
    client: Client,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move { api.skills().await }
    });
    let mut refetching_id = use_signal(|| Option::<String>::None);
    let mut feedback = use_signal(|| Option::<(bool, String)>::None);

    let onrefetch = use_callback(move |(id, name, revision): (String, String, u64)| {
        if refetching_id.read().is_some() {
            return;
        }
        let api = client.clone();
        refetching_id.set(Some(id.clone()));
        feedback.set(None);
        spawn(async move {
            match api.refetch_skill(&id, revision, false).await {
                Ok(resp) => {
                    feedback.set(Some((
                        true,
                        format!(
                            "Refetched {name} ({}). New sessions use this version.",
                            short_sha256(&resp.skill.sha256)
                        ),
                    )));
                    catalog.restart();
                }
                Err(err) => {
                    feedback.set(Some((
                        false,
                        format!("Refetch failed for {name}. Previous cache is unchanged. {err}"),
                    )));
                    catalog.restart();
                }
            }
            refetching_id.set(None);
        });
    });

    rsx! {
        div { class: "settings-heading asset-section-heading",
            h3 { "Remote catalog assets" }
            if is_admin {
                a {
                    class: "settings-link",
                    href: "/settings/skills/new",
                    onclick: move |event| {
                        event.prevent_default();
                        onnavigate.call(Route::Record {
                            page: "skills".to_owned(),
                            id: "new".to_owned(),
                        });
                    },
                    "New remote asset"
                }
            }
        }
        if let Some((is_ok, message)) = feedback() {
            p {
                role: if is_ok { "status" } else { "alert" },
                class: if is_ok { "settings-notice" } else { "settings-notice settings-error" },
                "{message}"
            }
        }
        match &*catalog.read_unchecked() {
            None => rsx! { p { role: "status", "Loading remote assets…" } },
            Some(Err(err)) => rsx! {
                mochiba_webui_settings_core::shared::Notice { message: err.to_string() }
                button { r#type: "button", onclick: move |_| catalog.restart(), "Retry" }
            },
            Some(Ok(items)) => {
                let remote_items: Vec<_> = items
                    .iter()
                    .filter(|row| {
                        row.value.definition.kind != AssetKind::Skill
                            && row.value.definition.source.is_remote()
                    })
                    .cloned()
                    .collect();
                rsx! {
                    if remote_items.is_empty() {
                        p { class: "settings-empty", "No remote catalog assets configured." }
                    } else {
                        ul { class: "settings-list",
                            for row in remote_items {
                                CatalogRow {
                                    key: "{row.id}",
                                    row: row.clone(),
                                    is_admin,
                                    is_refetching: refetching_id.read().as_deref() == Some(row.id.as_str()),
                                    onnavigate,
                                    onrefetch,
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
