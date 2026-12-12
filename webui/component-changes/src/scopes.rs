use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, GitOperation, GitRange, GitResult, SessionId};
#[derive(Clone, PartialEq)]
enum Comparison {
    Commit(String),
    Branch(String),
    Turn(u64),
}
impl Comparison {
    async fn request(
        &self,
        client: &Client,
        actor: ActorId,
        session: SessionId,
        path: Option<&str>,
    ) -> Result<GitResult, String> {
        let range = match self {
            Self::Turn(sequence) => {
                return client
                    .checkpoint_changes(session, *sequence, path)
                    .await
                    .map_err(|e| e.to_string());
            }
            Self::Commit(id) => GitRange::Commit { id: id.clone() },
            Self::Branch(base) => GitRange::Branch { base: base.clone() },
        };
        let action = if path.is_some() {
            GitOperation::Patch { range }
        } else {
            GitOperation::Files { range }
        };
        crate::operation(
            client,
            actor,
            session,
            path.unwrap_or_default().into(),
            action,
        )
        .await
    }
}
#[component]
pub(crate) fn History(
    client: Client,
    actor: ActorId,
    session: SessionId,
    oncontext: EventHandler<String>,
    only_turns: bool,
) -> Element {
    let mut opened = use_signal(|| false);
    let mut scope = use_signal(|| if only_turns { "turns" } else { "commits" }.to_owned());
    let mut comparison = use_signal(|| None::<Comparison>);
    let mut file = use_signal(String::new);
    let mut base = use_signal(String::new);
    let reader = client.clone();
    let history = use_resource(move || {
        let client = reader.clone();
        let visible = opened() && scope() == "commits";
        async move {
            if !visible {
                return Ok(Vec::new());
            }
            match crate::operation(
                &client,
                actor,
                session,
                String::new(),
                GitOperation::History,
            )
            .await?
            {
                GitResult::History { commits } => Ok(commits),
                _ => Err("Unexpected Git history".to_owned()),
            }
        }
    });
    let mut turn_cursor = use_signal(|| 0);
    let reader = client.clone();
    let turns = use_resource(move || {
        let client = reader.clone();
        let active = opened() && scope() == "turns";
        let cursor = turn_cursor();
        async move {
            if active {
                client
                    .checkpoints(session, cursor)
                    .await
                    .map(Some)
                    .map_err(|e| e.to_string())
            } else {
                Ok(None)
            }
        }
    });
    let reader = client.clone();
    let paths = use_resource(move || {
        let client = reader.clone();
        let op = comparison();
        async move {
            let Some(op) = op else { return Ok(Vec::new()) };
            match op.request(&client, actor, session, None).await? {
                GitResult::Files { paths, .. } => Ok(paths),
                _ => Err("Unexpected changed files".to_owned()),
            }
        }
    });
    let patch = use_resource(move || {
        let client = client.clone();
        let op = comparison();
        let path = file();
        async move {
            let Some(op) = op.filter(|_| !path.is_empty()) else {
                return Ok(String::new());
            };
            match op.request(&client, actor, session, Some(&path)).await? {
                GitResult::Patch { patch, .. } => Ok(patch),
                _ => Err("Unexpected patch".to_owned()),
            }
        }
    });
    let label = match comparison() {
        Some(Comparison::Commit(id)) => format!("commit {id}"),
        Some(Comparison::Branch(base)) => format!("against {base}"),
        Some(Comparison::Turn(n)) => format!("turn checkpoint {n}"),
        None => String::new(),
    };
    rsx! {section{class:"git-history",button{aria_expanded:opened(),onclick:move |_|opened.toggle(),"Compare changes"}
        if opened(){
            label{"Scope" select{value:scope,onchange:move|e|{scope.set(e.value());comparison.set(None);file.set(String::new());},
                if !only_turns {option{value:"commits","Commit"} option{value:"branches","Branch against base"}} option{value:"turns","Completed turn"}
            }}
            match scope().as_str(){
                "branches"=>rsx!{label{"Base branch or commit" input{value:base,oninput:move|e|base.set(e.value())}}button{disabled:!gatehouse_wire::is_git_ref(&base()),onclick:move |_|{comparison.set(Some(Comparison::Branch(base())));file.set(String::new());},"Compare"}},
                "turns"=>rsx!{if let Some(result)=&*turns.read(){match result{Ok(Some(page))=>rsx!{
                    for turn in &page.items {button{disabled:!turn.has_workspace_changeset,onclick:{let seq=turn.sequence;move |_|{comparison.set(Some(Comparison::Turn(seq)));file.set(String::new());}},"Turn {turn.sequence}"}}
                    if let Some(next)=page.next {button{onclick:move |_|turn_cursor.set(next),"Next page"}}
                    if turn_cursor()>0{button{onclick:move |_|turn_cursor.set(0),"First page"}}
                },Err(e)=>rsx!{p{role:"alert","{e}"}},_=>rsx!{}}}},
                _=>rsx!{if let Some(result)=&*history.read(){match result{Ok(rows)=>rsx!{select{aria_label:"Choose commit",onchange:move|e|{comparison.set(Some(Comparison::Commit(e.value())));file.set(String::new());}, option{value:"","Choose commit"} for row in rows {option{value:"{row.id}","{row.subject} ({row.id:.8})"}}}},Err(e)=>rsx!{p{role:"alert","{e}"}}}}}
            }
            if comparison().is_some(){if let Some(result)=&*paths.read(){match result{
                Ok(list)=>rsx!{if list.is_empty(){p{"No changed files."}}else{select{aria_label:"Review file",value:file,onchange:move|e|file.set(e.value()),option{value:"","Choose file"} for path in list{option{value:"{path}","{path}"}}}}},
                Err(e)=>rsx!{p{role:"alert","Comparison unavailable: {e}"}}
            }}}
            if !file().is_empty(){if let Some(result)=&*patch.read(){match result{
                Ok(value)=>rsx!{crate::patch::PatchReview{key:"{label}-{file}",path:file(),scope:label.clone(),patch:value.clone(),oncontext}},
                Err(e)=>rsx!{p{role:"alert","{e}"}}
            }}}
        }
    }}
}
