use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Document};
use gatehouse_wire::{AssetKind, CachedSkill};
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_settings_core::navigation::Route;

use super::status::{
    asset_kind_name, cached_file_count, credential_label, destination_label, fetch_status_detail,
    file_count_label, format_bytes, format_timestamp_utc, refresh_policy_long, short_sha256,
    source_detail, total_cached_bytes,
};

#[component]
pub(super) fn SkillDetail(
    client: Client,
    row: Document<CachedSkill>,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
    onchanged: EventHandler<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut feedback = use_signal(|| Option::<(bool, String)>::None);
    let mut needs_plugin_approval = use_signal(|| false);

    let has_credential = row.value.definition.credential_id.is_some();
    let cred_api = client.clone();
    let credentials = use_resource(move || {
        let api = cred_api.clone();
        async move {
            if has_credential {
                api.credentials().await.ok()
            } else {
                None
            }
        }
    });

    let def = &row.value.definition;
    let is_remote = def.source.is_remote();
    let is_unpinned_plugin =
        is_remote && def.kind == AssetKind::Plugin && def.expected_sha256.is_none();
    let creds_slice = credentials.read_unchecked();
    let loaded_creds = creds_slice.as_ref().and_then(Option::as_deref);

    let file_count = cached_file_count(&row.value);
    let total_bytes = total_cached_bytes(&row.value);
    let mut fields = vec![
        ("Asset ID".to_owned(), row.id.clone()),
        (
            "Asset kind".to_owned(),
            asset_kind_name(def.kind).to_owned(),
        ),
        ("Destination".to_owned(), destination_label(def)),
        (
            "Availability".to_owned(),
            if def.enabled {
                "Available to profiles"
            } else {
                "Disabled"
            }
            .to_owned(),
        ),
        ("Source".to_owned(), source_detail(&def.source)),
    ];
    if is_remote {
        fields.push((
            "Refresh mode".to_owned(),
            refresh_policy_long(def.refresh_policy).to_owned(),
        ));
        fields.push((
            "Credential".to_owned(),
            credential_label(loaded_creds, def.credential_id.as_deref()),
        ));
        if let Some(pin) = &def.expected_sha256 {
            fields.push(("Expected SHA-256".to_owned(), pin.clone()));
        }
    }
    if def.kind == AssetKind::Plugin {
        fields.push((
            "Plugin approval".to_owned(),
            if def.is_approved {
                "Approved"
            } else {
                "Not approved"
            }
            .to_owned(),
        ));
    }
    if is_remote {
        fields.push((
            "Last fetched".to_owned(),
            format_timestamp_utc(row.value.fetched_at),
        ));
        fields.push((
            "Last fetch status".to_owned(),
            fetch_status_detail(&row.value.last_fetch_status),
        ));
        if let Some(resolved) = &row.value.resolved_revision {
            fields.push(("Resolved revision".to_owned(), resolved.clone()));
        }
    }
    fields.push((
        "Cached files".to_owned(),
        format!(
            "{} ({})",
            file_count_label(file_count),
            format_bytes(total_bytes)
        ),
    ));
    fields.push(("SHA-256".to_owned(), row.value.sha256.clone()));

    let refetch_client = client.clone();
    let approve_client = client;
    let refetch_id = row.id.clone();
    let approve_id = row.id.clone();
    let revision = row.revision;
    let show_file_list = row.value.file_digests.len() > 1
        || (row.value.content.is_empty() && !row.value.file_digests.is_empty());

    rsx! {
        mochiba_webui_settings_core::record_page::DetailPage {
            title: def.name.clone(),
            page: "skills".to_owned(),
            id: row.id.clone(),
            can_edit: is_admin,
            onnavigate,
            fields,
            if is_admin && is_remote {
                div { class: "settings-actions",
                    button {
                        r#type: "button",
                        class: "refetch-action-btn",
                        disabled: busy(),
                        onclick: move |_| {
                            let api = refetch_client.clone();
                            let id = refetch_id.clone();
                            busy.set(true);
                            feedback.set(None);
                            spawn(async move {
                                match api.refetch_skill(&id, revision, false).await {
                                    Ok(resp) => {
                                        needs_plugin_approval.set(false);
                                        feedback.set(Some((
                                            true,
                                            format!(
                                                "Refetched verified content ({}). New sessions use this version.",
                                                short_sha256(&resp.skill.sha256)
                                            ),
                                        )));
                                        onchanged.call(());
                                    }
                                    Err(ApiError::Conflict) if is_unpinned_plugin => {
                                        needs_plugin_approval.set(true);
                                        feedback.set(Some((
                                            false,
                                            "Plugin digest changed upstream. Review the source and use Approve updated plugin & refetch to apply it.".to_owned(),
                                        )));
                                        onchanged.call(());
                                    }
                                    Err(error) => {
                                        feedback.set(Some((
                                            false,
                                            format!("Refetch failed. Previous cache is unchanged. {error}"),
                                        )));
                                        onchanged.call(());
                                    }
                                }
                                busy.set(false);
                            });
                        },
                        Icon {
                            kind: Glyph::Refresh,
                            size: 15,
                            class: busy().then_some("is-spinning"),
                        }
                        if busy() { "Refetching…" } else { "Refetch now" }
                    }
                    if is_unpinned_plugin || needs_plugin_approval() {
                        button {
                            r#type: "button",
                            class: "refetch-action-btn",
                            disabled: busy(),
                            onclick: move |_| {
                                let api = approve_client.clone();
                                let id = approve_id.clone();
                                busy.set(true);
                                feedback.set(None);
                                spawn(async move {
                                    match api.refetch_skill(&id, revision, true).await {
                                        Ok(resp) => {
                                            needs_plugin_approval.set(false);
                                            feedback.set(Some((
                                                true,
                                                format!(
                                                    "Approved updated plugin and refetched ({}).",
                                                    short_sha256(&resp.skill.sha256)
                                                ),
                                            )));
                                            onchanged.call(());
                                        }
                                        Err(error) => {
                                            feedback.set(Some((
                                                false,
                                                format!("Refetch failed. Previous cache is unchanged. {error}"),
                                            )));
                                            onchanged.call(());
                                        }
                                    }
                                    busy.set(false);
                                });
                            },
                            "Approve updated plugin & refetch"
                        }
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
            if show_file_list {
                h3 { "Cached files" }
                ul { class: "settings-list asset-file-list",
                    for (path, file) in &row.value.file_digests {
                        li { class: "settings-row", key: "{path}",
                            span { class: "asset-digest", "{path}" }
                            small { class: "asset-digest", "{format_bytes(file.size_bytes)} · {short_sha256(&file.sha256)}" }
                        }
                    }
                }
            }
            if row.value.content.is_empty() {
                p { class: "settings-notice", "Binary or multi-file asset. No inline text preview available." }
            } else {
                h3 { if def.kind == AssetKind::Skill { "SKILL.md" } else { "Content preview" } }
                if row.value.is_content_truncated {
                    p { class: "settings-notice", "Preview truncated at 64 KiB. Full verified content is stored in Gatehouse." }
                }
                pre { class: "record-source", "{row.value.content}" }
            }
        }
    }
}
