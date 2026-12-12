//! Workspace new-file and new-folder inline forms.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, FilesystemOperation, FilesystemResponse, SessionId};

#[component]
pub(crate) fn NewFile(
    client: Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    ondone: EventHandler<()>,
) -> Element {
    let mut expanded = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {div{class:"new-file",button{onclick:move |_|expanded.set(!expanded()),"New file"}
        if expanded(){form{onsubmit:move |e|{e.prevent_default();if busy(){return;}let filename=name();if filename.is_empty()||filename=="."||filename==".."||filename.contains(['/', '\\']){error.set("Enter a filename without directory separators.".into());return;}let target=if path.is_empty(){filename}else{format!("{path}/{filename}")};let api=client.clone();busy.set(true);spawn(async move{match mochiba_webui_provider_workbench::fs::request(&api,actor,session,target,FilesystemOperation::Create{bytes:vec![]}).await{Ok(FilesystemResponse::Created{..})=>{name.set(String::new());expanded.set(false);error.set(String::new());ondone.call(());},Ok(_)=>error.set("Unexpected create response.".into()),Err(e)=>error.set(e)}busy.set(false);});},label{"Filename" input{aria_label:"New filename",required:true,maxlength:255,value:name(),oninput:move |e|name.set(e.value())}}button{class:"primary",r#type:"submit",disabled:busy(),"Create file"}}
        }
        if !error().is_empty(){p{role:"alert",class:"error","{error}"}}
    }}
}

#[component]
pub(crate) fn NewFolder(
    client: Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    ondone: EventHandler<()>,
) -> Element {
    let mut expanded = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {
        div { class: "new-folder",
            button {
                onclick: move |_| {
                    expanded.set(!expanded());
                    error.set(String::new());
                },
                "New folder"
            }
            if expanded() {
                form {
                    onsubmit: move |event| {
                        event.prevent_default();
                        if busy() {
                            return;
                        }
                        let folder = name();
                        if folder.is_empty()
                            || folder == "."
                            || folder == ".."
                            || folder.contains(['/', '\\'])
                        {
                            error.set("Enter a folder name without directory separators.".into());
                            return;
                        }
                        let target = if path.is_empty() {
                            folder
                        } else {
                            format!("{path}/{folder}")
                        };
                        let api = client.clone();
                        busy.set(true);
                        spawn(async move {
                            match mochiba_webui_provider_workbench::fs::request(
                                &api,
                                actor,
                                session,
                                target,
                                FilesystemOperation::Mkdir,
                            )
                            .await
                            {
                                Ok(FilesystemResponse::DirectoryCreated { .. }) => {
                                    name.set(String::new());
                                    expanded.set(false);
                                    error.set(String::new());
                                    ondone.call(());
                                }
                                Ok(_) => error.set("Unexpected mkdir response.".into()),
                                Err(failure) => error.set(failure),
                            }
                            busy.set(false);
                        });
                    },
                    label {
                        "Folder name"
                        input {
                            aria_label: "New folder name",
                            required: true,
                            maxlength: 255,
                            value: name(),
                            oninput: move |event| name.set(event.value()),
                        }
                    }
                    button {
                        class: "primary",
                        r#type: "submit",
                        disabled: busy(),
                        "Create folder"
                    }
                }
            }
            if !error().is_empty() {
                p { role: "alert", class: "error", "{error}" }
            }
        }
    }
}
