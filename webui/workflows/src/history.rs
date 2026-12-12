use crate::time;
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::RequestId;
use gloo_timers::future::TimeoutFuture;

#[component]
pub(crate) fn History(
    client: Client,
    id: RequestId,
    refresh: u64,
    onchange: EventHandler<()>,
) -> Element {
    let mut cursor = use_signal(|| None::<RequestId>);
    let mut generation = use_signal(|| 0u64);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let api = client.clone();
    let page = use_resource(use_reactive!(|(refresh)| {
        let _ = generation();
        let _ = refresh;
        let after = cursor();
        let api = api.clone();
        async move { api.workflow_runs(id, after).await }
    }));
    let active = page.read().as_ref().is_some_and(|p| {
        p.as_ref()
            .is_ok_and(|p| p.items.iter().any(|run| !run.status.is_terminal()))
    });
    let mut was_active = use_signal(|| false);
    use_effect(use_reactive!(|(active)| {
        if *was_active.peek() && !active {
            onchange.call(());
        }
        was_active.set(active);
    }));
    let _poll = use_resource(use_reactive!(|(active)| async move {
        if active {
            loop {
                TimeoutFuture::new(4000).await;
                generation += 1;
            }
        }
    }));
    let cancel = use_callback(move |run| {
        if busy() {
            return;
        }
        busy.set(true);
        let api = client.clone();
        spawn(async move {
            match api.cancel_workflow(id, run).await {
                Ok(_) => {
                    generation += 1;
                    error.set(String::new());
                    onchange.call(());
                }
                Err(e) => error.set(e.to_string()),
            }
            busy.set(false);
        });
    });
    rsx! {section{class:"workflow-history",h4{"Run history"}
        if !error().is_empty(){p{role:"alert","{error}"}}
        match &*page.read(){
            None=>rsx!{p{role:"status","Loading runs…"}},
            Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{onclick:move |_|generation+=1,"Retry"}},
            Some(Ok(p))=>rsx!{
                if p.items.is_empty(){p{"No runs yet."}}
                for run in &p.items{
                    details{key:"{run.id}",summary{"{run.status.label()} · {trigger_label(&run.trigger)} · {time::display(run.started_at)} · {run.evidence.iter().filter(|e|e.success==Some(true)).count()} / {run.steps.len()} steps"}
                        if let Some(detail)=&run.detail{p{"{detail}"}}
                        ol{for (i,prompt) in run.steps.iter().enumerate(){li{key:"{i}",pre{"{prompt}"}
                            if let Some(e)=run.evidence.get(i){a{href:"/sessions/{e.session}", "{step_label(e.success)} · {time::display(e.sent_at)}"}}
                            else{span{"Pending"}}
                        }}}
                        if !run.status.is_terminal(){button{disabled:busy(),onclick:{let run=run.id;move |_|cancel.call(run)},"Cancel remaining steps"}}
                    }
                }
                nav{class:"workflow-actions",aria_label:"Run history pages",if cursor().is_some(){button{onclick:move |_|cursor.set(None),"Newest runs"}}if let Some(next)=p.next{button{onclick:move |_|cursor.set(Some(next)),"Older runs"}}}
            }
        }
    }}
}

fn trigger_label(trigger: &wire_workflows::WorkflowTrigger) -> String {
    match trigger {
        wire_workflows::WorkflowTrigger::Manual => "Manual".into(),
        wire_workflows::WorkflowTrigger::Scheduled => "Scheduled".into(),
        wire_workflows::WorkflowTrigger::Webhook { event, .. } => match event.as_deref() {
            Some(ev) if !ev.is_empty() => format!("Webhook ({ev})"),
            _ => "Webhook".into(),
        },
    }
}

fn step_label(success: Option<bool>) -> &'static str {
    match success {
        Some(true) => "Completed",
        Some(false) => "Failed",
        None => "Dispatched",
    }
}
