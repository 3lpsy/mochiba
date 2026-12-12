use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile, Revision};
use mochiba_webui_settings_core::navigation::Route;
use sha2::{Digest, Sha256};

#[component]
pub fn Assets(
    client: Client,
    is_admin: bool,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut profiles = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let mut selected = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let id = mochiba_webui_settings_core::record_page::selected_id(&route);
    let creating = id == Some("new");
    let rows = profiles.read_unchecked();
    if let Some(Err(error)) = rows.as_ref() {
        return rsx! {
            mochiba_webui_settings_core::shared::Notice { message: error.to_string() }
            button { r#type: "button", onclick: move |_| profiles.restart(), "Retry" }
        };
    }
    let Some(Ok(rows)) = rows.as_ref() else {
        return rsx! { p { role: "status", "Loading assets…" } };
    };
    let found = id.and_then(|id| {
        rows.iter().find_map(|row| {
            row.value
                .assets
                .iter()
                .enumerate()
                .find(|(_, asset)| asset_id(&row.id, asset) == id)
                .map(|(index, _)| (row.clone(), index))
        })
    });
    if creating || matches!(route, Route::EditRecord { .. }) {
        if !is_admin {
            return rsx! { p { role: "alert", "Administrator access is required to manage assets." } };
        }
        let row = if creating {
            rows.iter().find(|row| row.id == selected()).cloned()
        } else {
            found.as_ref().map(|(row, _)| row.clone())
        };
        return rsx! {
            h2 { if creating { "New asset" } else { "Edit asset" } }
            if creating {
                label { "Profile"
                    select {
                        aria_label: "Asset profile",
                        value: selected(),
                        onchange: move |event| selected.set(event.value()),
                        option { value: "", "Choose profile" }
                        for row in rows {
                            option { value: row.id.clone(), selected: selected() == row.id, "{row.value.name}" }
                        }
                    }
                }
            }
            if let Some(row) = row {
                crate::assets_form::AssetForm {
                    key: "{row.id}-{row.revision}",
                    client,
                    row,
                    existing: if creating { None } else { found.map(|(_, index)| index) },
                    ondone: move |()| {
                        profiles.restart();
                        onnavigate.call(Route::Page("assets".to_owned()));
                    },
                    oncancel: move |()| onnavigate.call(Route::Page("assets".to_owned())),
                }
            } else if !creating {
                p { role: "alert", "Asset unavailable." }
            }
            if creating && selected().is_empty() {
                button { r#type: "button", onclick: move |_| onnavigate.call(Route::Page("assets".to_owned())), "Cancel" }
            }
        };
    }
    if id.is_some() {
        let Some((row, index)) = found else {
            return rsx! { p { role: "alert", "Asset unavailable." } };
        };
        let asset = row.value.assets[index].clone();
        let id = asset_id(&row.id, &asset);
        return rsx! {
            mochiba_webui_settings_core::record_page::DetailPage {
                title: asset.target.clone(),
                page: "assets".to_owned(),
                id,
                can_edit: is_admin,
                onnavigate,
                fields: vec![
                    ("Profile".to_owned(), row.value.name.clone()),
                    ("Destination".to_owned(), format!("{:?}", asset.placement)),
                    ("Type".to_owned(), format!("{:?}", asset.kind)),
                    ("Size".to_owned(), format!("{} bytes", asset.content.len())),
                    ("Approved".to_owned(), if asset.is_approved { "Yes" } else { "No" }.into()),
                ],
                h3 { "Content" }
                pre { class: "record-source", "{String::from_utf8_lossy(&asset.content)}" }
                if is_admin {
                    details {
                        summary { "Remove asset" }
                        p { "Remove this file from future sessions. Existing session copies remain." }
                        button {
                            r#type: "button",
                            class: "danger",
                            disabled: busy(),
                            onclick: move |_| {
                                let api = client.clone();
                                let mut value = row.value.clone();
                                value.assets.remove(index);
                                let revision = row.revision;
                                busy.set(true);
                                spawn(async move {
                                    match api.put_profile(&Revision { expected_revision: Some(revision), value }).await {
                                        Ok(_) => {
                                            profiles.restart();
                                            onnavigate.call(Route::Page("assets".to_owned()));
                                        }
                                        Err(failure) => error.set(failure.to_string()),
                                    }
                                    busy.set(false);
                                });
                            },
                            "Confirm remove asset"
                        }
                    }
                }
                mochiba_webui_settings_core::shared::Notice { message: error() }
            }
        };
    }

    rsx! {
        div { class: "settings-heading",
            h2 { "Assets" }
            if is_admin {
                button {
                    r#type: "button",
                    class: "primary",
                    onclick: move |_| onnavigate.call(Route::Record {
                        page: "assets".to_owned(),
                        id: "new".to_owned(),
                    }),
                    "New asset"
                }
            }
        }
        p { "Files injected at explicit locations in the harness home or workspace." }
        if rows.iter().all(|row| row.value.assets.is_empty()) {
            p { class: "settings-empty", "No assets configured." }
        }
        ul { class: "settings-list",
            for row in rows {
                for asset in &row.value.assets {
                    mochiba_webui_settings_core::record_page::RecordLink {
                        title: asset.target.clone(),
                        subtitle: format!("{} · {:?} · {} bytes", row.value.name, asset.placement, asset.content.len()),
                        route: Route::Record {
                            page: "assets".to_owned(),
                            id: asset_id(&row.id, asset),
                        },
                        onnavigate,
                    }
                }
            }
        }
        crate::skills::RemoteCatalogAssets { client, is_admin, onnavigate }
    }
}

fn asset_id(profile: &str, asset: &gatehouse_wire::ResolvedAsset) -> String {
    format!(
        "{profile}_{:x}",
        Sha256::digest(format!("{:?}\n{}", asset.placement, asset.target).as_bytes())
    )
}
