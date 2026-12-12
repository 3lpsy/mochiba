use dioxus::dioxus_core::Runtime;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, FilesystemOperation, FilesystemResponse, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};

use mochiba_webui_provider_workbench::WorktreeRequests;

#[component]
pub fn WorktreeSummary(
    client: Client,
    actor: ActorId,
    session: SessionId,
    completed_turn: ReadSignal<Option<(SessionId, u64)>>,
    onopen: EventHandler<()>,
) -> Element {
    let mut refresh = use_signal(|| 0_u64);
    use_future(move || async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(60_000).await;
            if web_sys::window()
                .and_then(|w| w.document())
                .is_some_and(|d| !d.hidden())
            {
                refresh += 1;
            }
        }
    });
    let requests = use_context::<WorktreeRequests>();
    let mut status = use_signal(|| None);
    use_resource(move || {
        let _ = refresh();
        let _ = completed_turn();
        let permit = requests.reserve();
        let scope = requests.scope;
        let api = client.clone();
        async move {
            let permit = permit.await;
            // Once dispatched, the read owns its place in the queue even if the header unmounts.
            Runtime::current().in_scope(scope, || {
                spawn(async move {
                    let _permit = permit;
                    let result = mochiba_webui_provider_workbench::fs::request(
                        &api,
                        actor,
                        session,
                        String::new(),
                        FilesystemOperation::Changes,
                    )
                    .await
                    .and_then(|response| match response {
                        FilesystemResponse::ChangedFiles {
                            is_repository: true,
                            branch,
                            files,
                            is_truncated,
                        } => Ok(Some((branch, files.len(), is_truncated))),
                        FilesystemResponse::ChangedFiles { .. } => Ok(None),
                        _ => Err("Unexpected changes response.".to_owned()),
                    });
                    if let Ok(mut value) = status.try_write() {
                        *value = Some(result);
                    }
                })
            });
        }
    });
    let snapshot = status.read();
    let (branch, label, has_changes) = match snapshot.as_ref() {
        None | Some(Ok(None)) => return rsx! {},
        Some(Err(_)) => (None, "Changes unavailable".to_string(), false),
        Some(Ok(Some((branch, count, truncated)))) => {
            let label = match (*count, *truncated) {
                (0, true) => "Change list truncated".to_string(),
                (count, true) => format!("{count}+ changed files"),
                (0, false) => "Clean".to_string(),
                (1, false) => "1 changed file".to_string(),
                (count, false) => format!("{count} changed files"),
            };
            (branch.as_deref(), label, *count > 0)
        }
    };
    let name = match branch {
        Some("HEAD") => "Detached HEAD",
        Some(name) => name,
        None => "Working tree",
    };
    rsx! {
        button {class:"worktree-summary", r#type:"button", title:"Review workspace changes", aria_label:"Open changes: {name}, {label}", onclick:move |_|onopen.call(()),
            Icon{kind:Glyph::Branch}
            span{class:"worktree-ref","{name}"}
            span{class:if has_changes {"worktree-state changed"}else{"worktree-state"},"{label}"}
            Icon{kind:Glyph::Forward}
        }
    }
}
