use crate::{commit, file, forge, picker, presentation, scopes, turn_scope};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, FilesystemOperation, FilesystemResponse, SessionId};
use mochiba_webui_provider_workbench::Document;

#[component]
pub fn Changes(
    client: Client,
    actor: ActorId,
    session: SessionId,
    is_runtime_available: bool,
    onopen: EventHandler<Document>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut revision = use_signal(|| 0_u32);
    let mut selected = use_signal(|| None::<(String, bool)>);
    let mut turn_scope = use_signal(|| None::<(u64, Option<String>)>);
    let mut show_files = use_signal(|| false);
    let mut show_tools = use_signal(|| false);

    use_effect(move || {
        let pending = workspaces
            .read()
            .0
            .get(&session)
            .and_then(|ws| ws.pending_diff.clone());
        let Some(target) = pending else {
            return;
        };
        if let Some(ws) = workspaces.write().0.get_mut(&session) {
            ws.pending_diff = None;
        }
        show_files.set(false);
        show_tools.set(false);
        if let Some(seq) = target.turn_sequence {
            turn_scope.set(Some((seq, target.path)));
        } else {
            turn_scope.set(None);
            if let Some(path) = target.path {
                selected.set(Some((path, false)));
            }
        }
    });
    let list_client = client.clone();
    let listing = use_resource(move || {
        let _ = revision();
        let client = list_client.clone();
        async move {
            if !is_runtime_available {
                return Ok((false, Vec::new(), false));
            }
            match mochiba_webui_provider_workbench::fs::request(
                &client,
                actor,
                session,
                String::new(),
                FilesystemOperation::Changes,
            )
            .await?
            {
                FilesystemResponse::ChangedFiles {
                    is_repository,
                    files,
                    is_truncated,
                    ..
                } => Ok((is_repository, files, is_truncated)),
                _ => Err("Unexpected changes response.".to_owned()),
            }
        }
    });
    let snapshot = listing.read();
    let repository = snapshot
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .filter(|(is_repo, _, _)| *is_repo);
    let files = repository.map_or(&[][..], |(_, files, _)| files.as_slice());
    let active = picker::selected_file(files, selected.read().as_ref());
    let file_count = files.len();
    let single = matches!(files, [file] if !(presentation::is_in_group(file,true) && presentation::is_in_group(file,false)))
        && repository.is_some_and(|(_, _, truncated)| !truncated);
    let active_turn_scope = turn_scope();
    if let Some((sequence, initial_path)) = active_turn_scope {
        return rsx! {
            section { class: "changes", aria_label: "Git changes",
                style { {include_str!("review.css")} }
                turn_scope::TurnDiffView {
                    key: "turn-scope-{sequence}-{initial_path:?}",
                    client,
                    actor,
                    session,
                    sequence,
                    initial_path,
                    onback: move |()| turn_scope.set(None),
                    onopen,
                    oncontext,
                }
            }
        };
    }
    rsx! { section { class:if single {"changes single-review"} else {"changes"}, aria_label:"Git changes",
        style { {include_str!("review.css")} }
        div { class:"review-toolbar",
            span { class:"review-branch",
                mochiba_webui_component_icons::Icon {kind:mochiba_webui_component_icons::Glyph::Branch}
                if active.is_some_and(|(_,staged)|staged) { "Staged" } else if repository.is_some() { "Working tree" } else { "Changes" }
            }
            if file_count > 0 {
                button { class:"files-trigger", aria_expanded:show_files(), aria_label:"Choose changed file",
                    onclick:move |_| {show_files.toggle(); show_tools.set(false);},
                    if file_count == 1 { "1 file" } else { "{file_count} files" }
                    mochiba_webui_component_icons::Icon { kind:mochiba_webui_component_icons::Glyph::Chevron }
                }
            }
            div { class:"review-toolbar-end",
                button { title:"Refresh changes", aria_label:"Refresh changes", onclick:move |_| revision+=1,
                    mochiba_webui_component_icons::Icon { kind:mochiba_webui_component_icons::Glyph::Refresh }
                }
                button { title:"Review actions", aria_label:"Review actions", aria_expanded:show_tools(),
                    onclick:move |_| {show_tools.toggle(); show_files.set(false);},
                    mochiba_webui_component_icons::Icon { kind:mochiba_webui_component_icons::Glyph::More }
                }
            }
        }
        if file_count > 0 {
            div { hidden:!show_files(), class:"review-picker",
                picker::FileList { files:files.to_vec(), active:active.map(|(file, stage)| (file.path.clone(), stage)),
                    onselect:move |value| { selected.set(Some(value)); show_files.set(false); } }
                if repository.is_some_and(|(_,_,truncated)| *truncated) {
                    p {role:"status", "Showing a limited set of changes. Use the terminal for the complete list."}
                }
            }
        }
        div { hidden:!show_tools(), class:"review-tools",
            if snapshot.is_some() {
                scopes::History { key:"{repository.is_none()}", client:client.clone(), actor, session, oncontext, only_turns:repository.is_none() }
            }
            if repository.is_some() {
                commit::Commit {client:client.clone(), actor,session,revision,oncontext,
                    changed:files.iter().filter(|file|presentation::is_in_group(file,true)).map(|file|file.path.clone()).collect::<Vec<_>>()}
            }
            forge::ForgePanel {client:client.clone(),actor,session,oncontext,is_runtime_available}
        }
        match snapshot.as_ref() {
            None => rsx! { p {role:"status", "Checking workspace changes…"} },
            Some(Err(error)) => rsx! { p {role:"alert", class:"error", "{error}"} },
            Some(Ok((false,_,_))) => rsx! {p { "No working tree available." } },
            Some(Ok(_)) if files.is_empty() => rsx! { p { "No changes in this workspace." } },
            _ => rsx! {},
        }
        if let Some((file, is_staged)) = active {
            file::FileChange { key:"{file.path}-{is_staged}-{revision}", client, actor, session, file:file.clone(), is_staged, single, onopen, oncontext, onupdated:move|()|revision+=1 }
        }
    } }
}

pub(crate) async fn operation(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    operation: gatehouse_wire::GitOperation,
) -> Result<gatehouse_wire::GitResult, String> {
    match mochiba_webui_provider_workbench::fs::request(
        client,
        actor,
        session,
        path,
        FilesystemOperation::Git { operation },
    )
    .await?
    {
        FilesystemResponse::Git { result } => Ok(result),
        _ => Err("Unexpected Git response".into()),
    }
}
