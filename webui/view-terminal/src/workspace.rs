use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, SessionId};

#[component]
pub fn TerminalWorkspace(
    client: Client,
    session: SessionId,
    actor: ActorId,
    font_size: u16,
    #[props(default = true)] is_pty_supported: bool,
    onfontchange: EventHandler<u16>,
    onclose: EventHandler<()>,
    #[props(default)] oncontext: EventHandler<String>,
) -> Element {
    let restored = use_hook(|| crate::persistence::load_layout(actor, session));
    let mut restored_panes = use_signal(|| {
        restored
            .as_ref()
            .into_iter()
            .flat_map(|layout| layout.tabs.iter().flat_map(|tab| tab.panes.iter().copied()))
            .collect::<std::collections::BTreeSet<_>>()
    });
    let mut layout = use_signal(|| restored.unwrap_or_default());
    use_effect(move || crate::persistence::save_layout(actor, session, &layout.read()));
    let mut status = use_signal(String::new);
    let mut close_pending = use_signal(|| false);
    let mut refresh = use_signal(|| 0_u32);
    let list_client = client.clone();
    let available = use_resource(move || {
        let _ = refresh();
        let client = list_client.clone();
        async move {
            if !is_pty_supported {
                return Ok(Vec::new());
            }
            client.list_terminals(session).await
        }
    });
    if !is_pty_supported {
        return rsx! {
            style { {include_str!("workspace.css")} }
            section {
                class: "terminal-workspace",
                aria_label: "Workspace terminals",
                style: "--terminal-font-size:{font_size}px",
                div { class: "terminal-workspace-toolbar",
                    strong { "Terminal" }
                    button {
                        aria_label: "Close terminal",
                        title: "Close terminal panel",
                        onclick: move |_| onclose.call(()),
                        "−"
                    }
                }
                p { class: "terminal-unavailable", role: "status", {crate::view::UNSUPPORTED_STATUS} }
            }
        };
    }
    let closer = client.clone();
    let snapshot = layout.read().clone();
    rsx! {
        style { {include_str!("workspace.css")} }
        section {class:"terminal-workspace",aria_label:"Workspace terminals",style:"--terminal-font-size:{font_size}px",
            div {class:"terminal-workspace-toolbar",
                strong { "Terminal" }
                button {aria_label:"Split terminal into columns",title:"Add a column, up to 5. Each cell runs its own shell.",disabled:!snapshot.is_split_allowed(true),onclick:move |_|layout.write().split(true),SplitIcon {is_column:true}}
                button {aria_label:"Split terminal into rows",title:"Add a row, up to 5. Up to 50 shells per session.",disabled:!snapshot.is_split_allowed(false),onclick:move |_|layout.write().split(false),SplitIcon {is_column:false}}
                button {aria_label:"Decrease terminal font size",title:"Smaller text in all terminals",disabled:font_size<=9,onclick:move |_|onfontchange.call(font_size.saturating_sub(1).max(9)),"A−"}
                button {aria_label:"Increase terminal font size",title:"Larger text in all terminals",disabled:font_size>=24,onclick:move |_|onfontchange.call((font_size+1).min(24)),"A+"}
                button {aria_label:"New terminal",title:"New terminal tab",disabled:!snapshot.is_add_allowed(),onclick:move |_|layout.write().add_tab(),"+"}
                button {aria_label:"Close terminal",title:"Close this tab and its shells",disabled:close_pending(),onclick:move |_|{
                    let Some(tab)=layout.read().tabs.get(layout.read().active).cloned() else{return;};
                    let client=closer.clone();close_pending.set(true);status.set(String::new());
                    spawn(async move{
                        for pane in &tab.panes { if let Err(e)=client.terminal_close(session,*pane).await && e!=gatehouse_webui_api::ApiError::NotFound {status.set(e.to_string());close_pending.set(false);return;} }
                        let mut state=layout.write();
                        if let Some(index)=state.tabs.iter().position(|t|t.id==tab.id){state.active=index;state.close_tab();}
                        crate::persistence::save_layout(actor,session,&state);if state.tabs.is_empty(){onclose.call(());}
                        close_pending.set(false);refresh+=1;
                    });
                },"−"}
            }
            if !status().is_empty(){p{role:"alert","{status}"}}
            if let Some(Ok(ids))=&*available.read(){
                for pane in ids.iter().filter(|id| !snapshot.tabs.iter().any(|tab|tab.panes.contains(id))) {
                    button {key:"{pane}",disabled:!snapshot.is_add_allowed(),onclick:{let pane=*pane; move |_|{restored_panes.write().insert(pane);layout.write().attach(pane);}},"Reconnect shell {pane.to_string().chars().take(8).collect::<String>()}"}
                }
            }
            div {class:"terminal-workspace-body",
                div {class:"terminal-tab-content",
                    for (index,tab) in snapshot.tabs.iter().enumerate() {
                        div {key:"{tab.id}",id:"terminal-tab-{tab.id}",role:"tabpanel",aria_label:"Terminal {tab.number}",class:if index==snapshot.active{"terminal-grid"}else{"terminal-grid terminal-tab-hidden"},style:"grid-template-columns:repeat({tab.columns},minmax(150px,1fr));grid-template-rows:repeat({tab.rows},minmax(80px,1fr))",
                            for (pane_index,pane) in tab.panes.iter().enumerate() {
                                crate::view::Terminal {
                                    key: "{pane}",
                                    client: client.clone(),
                                    session,
                                    terminal_id: *pane,
                                    tab_number: tab.number,
                                    number: pane_index + 1,
                                    total_panes: tab.panes.len(),
                                    is_restored: restored_panes.read().contains(pane),
                                    // Keep at most one terminal SSE stream open so HTTP/1.1 origins never exhaust Chrome's 6-socket pool.
                                    is_live_stream_allowed: index == snapshot.active && pane_index == 0,
                                    oncontext,
                                }
                            }
                        }
                    }
                }
                div {class:"terminal-tab-rail",role:"tablist",aria_label:"Terminal tabs",aria_orientation:"horizontal",
                    for (index,tab) in snapshot.tabs.iter().enumerate() {
                        button {key:"{tab.id}",role:"tab",aria_selected:index==snapshot.active,aria_controls:"terminal-tab-{tab.id}",tabindex:if index==snapshot.active{"0"}else{"-1"},
                            onclick:move |_|layout.write().active=index,
                            onkeydown:move |event|{let next=match event.key(){Key::ArrowRight|Key::ArrowDown=>Some((index+1)%layout.read().tabs.len()),Key::ArrowLeft|Key::ArrowUp=>Some(index.checked_sub(1).unwrap_or(layout.read().tabs.len()-1)),Key::Home=>Some(0),Key::End=>Some(layout.read().tabs.len()-1),_=>None};if let Some(next)=next{event.prevent_default();layout.write().active=next;crate::sizing::focus_tab(session,next);}},
                            "Terminal {tab.number}"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn SplitIcon(is_column: bool) -> Element {
    rsx! { svg {width:"16",height:"16",view_box:"0 0 16 16",fill:"none",stroke:"currentColor",stroke_width:"1.25","aria-hidden":"true",
        rect {x:"2",y:"2",width:"12",height:"12",rx:"1"}
        if is_column {path {d:"M8 2v12"}} else {path {d:"M2 8h12"}}
    } }
}
