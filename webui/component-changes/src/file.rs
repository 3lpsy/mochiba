use crate::{operation, patch, presentation};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, ChangedFile, FilesystemOperation, FilesystemResponse, GitOperation, SessionId,
};
use mochiba_webui_provider_workbench::Document;

#[component]
pub(crate) fn FileChange(
    client: Client,
    actor: ActorId,
    session: SessionId,
    file: ChangedFile,
    is_staged: bool,
    single: bool,
    onupdated: EventHandler<()>,
    onopen: EventHandler<Document>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut error = use_signal(String::new);
    let mut is_opening = use_signal(|| false);
    let stage_client = client.clone();
    let stage_path = file.path.clone();
    let patch_client = client.clone();
    let path = file.path.clone();
    let is_untracked = file.index_status == "?";
    let patch = use_resource(move || {
        let client = patch_client.clone();
        let path = path.clone();
        async move {
            if is_untracked {
                return Ok((String::new(), false));
            }
            match mochiba_webui_provider_workbench::fs::request(
                &client,
                actor,
                session,
                path,
                FilesystemOperation::Diff { is_staged },
            )
            .await?
            {
                FilesystemResponse::Diff {
                    patch,
                    is_truncated,
                } => Ok((patch, is_truncated)),
                _ => Err("Unexpected diff response.".to_owned()),
            }
        }
    });
    let scope = if is_staged {
        "Staged changes"
    } else {
        "Working tree changes"
    };
    let mut staging = use_signal(|| false);
    rsx! { section { class: "file-change", aria_label: "Selected change",
        match patch.read().as_ref() {
            Some(Ok((value, _))) if !value.is_empty() => rsx! {
                patch::PatchReview {
                    path: file.path.clone(),
                    scope: scope.to_owned(),
                    patch: value.clone(),
                    oncontext,
                    onopenline: {
                        let open_path = file.path.clone();
                        Some(EventHandler::new(move |line| {
                            workspaces
                                .write()
                                .0
                                .entry(session)
                                .or_default()
                                .request_open_file(open_path.clone(), Some(line));
                        }))
                    },
                }
            },
            result => rsx! {
                patch::FileHeading { path:file.path.clone(), scope:scope.to_owned(), children:rsx!{} }
                match result {
                    None => rsx! { p { role:"status", "Loading diff…" } },
                    Some(Err(failure)) => rsx! { p { role:"alert", class:"error", "{failure}" } },
                    Some(Ok(_)) if is_untracked => rsx! { p { "New file. Open it to review its contents." } },
                    Some(Ok(_)) => rsx! { p { "No text diff is available for this change." } },
                }
            },
        }
        if let Some(Ok((_, true))) = &*patch.read() {
            p { role:"status", "Diff limited to 64 KiB. Use the terminal for the complete patch." }
        }
        div { class:"file-actions",
            span {class:"file-status",
                if single { if is_staged { "Staged · " } else { "Working tree · " } }
                "{presentation::status_label(&file, is_staged)}"
            }
            button { disabled: is_opening() || presentation::is_deleted(&file), onclick: move |_| {
                if is_opening() { return; }
                is_opening.set(true);
                error.set(String::new());
                let client = client.clone();
                let path = file.path.clone();
                spawn(async move {
                    match open_file(&client, actor, session, path).await {
                        Ok(document) => onopen.call(document),
                        Err(failure) => error.set(failure),
                    }
                    is_opening.set(false);
                });
            }, if is_opening() { "Opening…" } else { "Open file" } }
            button {disabled:staging(), onclick:move |_| {
                if staging() { return; }
                staging.set(true);
                error.set(String::new());
                let api=stage_client.clone();
                let path=stage_path.clone();
                spawn(async move {
                    let op=if is_staged {GitOperation::Unstage} else {GitOperation::Stage};
                    match operation(&api,actor,session,path,op).await {
                        Ok(_) => onupdated.call(()),
                        Err(e) => error.set(e),
                    }
                    staging.set(false);
                });
            }, if is_staged { "Unstage file" } else { "Stage file" } }
        }
        if !error().is_empty() { p { class: "error", role: "alert", "{error}" } }
    } }
}

pub(crate) async fn open_file(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
) -> Result<Document, String> {
    let is_write_supported = matches!(
        mochiba_webui_provider_workbench::fs::request(
            client,
            actor,
            session,
            String::new(),
            FilesystemOperation::Capabilities
        )
        .await,
        Ok(FilesystemResponse::Capabilities {
            is_write_supported: true,
            ..
        })
    );

    mochiba_webui_provider_workbench::fs::open_workspace_file(
        client,
        actor,
        session,
        path,
        None,
        is_write_supported,
    )
    .await
}
