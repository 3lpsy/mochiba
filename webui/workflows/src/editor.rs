use crate::time;
use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, WorkerTemplate, format_template_option, format_template_summary,
};
use gatehouse_wire::{RequestId, SessionId};
use wire_workflows::{SaveWorkflow, Workflow, WorkflowDefinition, WorkflowTarget};

#[component]
pub(crate) fn Editor(
    client: Client,
    workflow: Option<Workflow>,
    ondone: EventHandler<()>,
) -> Element {
    let original = workflow.as_ref().map(|w| &w.definition);
    let id = use_signal(|| workflow.as_ref().map_or_else(RequestId::new, |w| w.id));
    let revision = workflow.as_ref().map(|w| w.revision);
    let mut name = use_signal(|| original.map_or_else(String::new, |w| w.name.clone()));
    let mut source =
        use_signal(|| original.map_or_else(String::new, |w| w.source_session.to_string()));
    let mut target = use_signal(|| {
        match original.map(|w| &w.target) {
            Some(WorkflowTarget::FreshSession) => "fresh",
            Some(WorkflowTarget::WorkerTemplate { .. }) => "template",
            _ => "thread",
        }
        .to_owned()
    });
    let mut template = use_signal(|| match original.map(|w| &w.target) {
        Some(WorkflowTarget::WorkerTemplate { template_id }) => template_id.clone(),
        _ => String::new(),
    });
    let mut steps =
        use_signal(|| original.map_or_else(|| vec![String::new()], |w| w.steps.clone()));
    let schedule = original.and_then(|w| w.schedule.clone());
    let mut timing = use_signal({
        let schedule = schedule.clone();
        move || {
            match &schedule {
                None => "manual",
                Some(s) if s.cron.is_some() => "cron",
                Some(s) if s.interval_seconds.is_some() => "repeat",
                Some(_) => "once",
            }
            .to_owned()
        }
    });
    let mut start = use_signal({
        let schedule = schedule.clone();
        move || {
            schedule
                .as_ref()
                .filter(|s| s.start_at > 0)
                .map_or_else(String::new, |s| time::input(s.start_at))
        }
    });
    let mut interval = use_signal({
        let schedule = schedule.clone();
        move || {
            schedule
                .as_ref()
                .and_then(|s| s.interval_seconds)
                .unwrap_or(86_400)
                .to_string()
        }
    });
    let cron_expr = use_signal({
        let schedule = schedule.clone();
        move || {
            schedule
                .as_ref()
                .and_then(|s| s.cron.clone())
                .unwrap_or_else(|| "0 9 * * 1-5".to_owned())
        }
    });
    let cron_tz = use_signal(move || {
        schedule
            .as_ref()
            .and_then(|s| s.timezone.clone())
            .filter(|tz| !tz.trim().is_empty())
            .unwrap_or_else(|| "UTC".to_owned())
    });
    let mut cursor = use_signal(|| None::<String>);
    let api = client.clone();
    let sessions = use_resource(move || {
        let api = api.clone();
        let after = cursor();
        async move { api.sessions(after.as_deref()).await }
    });
    let api = client.clone();
    let templates = use_resource(move || {
        let api = api.clone();
        let needed = target() == "template";
        async move {
            if needed {
                api.worker_templates().await
            } else {
                Ok(vec![])
            }
        }
    });
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let save = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        error.set(String::new());
        let Ok(source_session) = source().parse::<SessionId>() else {
            error.set("Choose a source thread.".into());
            return;
        };
        let target = match target().as_str() {
            "fresh" => WorkflowTarget::FreshSession,
            "template" => WorkflowTarget::WorkerTemplate {
                template_id: template(),
            },
            _ => WorkflowTarget::Thread,
        };
        let schedule = match time::build_schedule(
            &timing(),
            &start(),
            &interval(),
            &cron_expr(),
            &cron_tz(),
        ) {
            Ok(s) => s,
            Err(msg) => {
                error.set(msg);
                return;
            }
        };
        let definition = WorkflowDefinition {
            name: name().trim().into(),
            steps: steps(),
            source_session,
            target,
            schedule,
        };
        if !definition.is_valid() {
            error.set("Check the name, target, steps and schedule. Repeat intervals range from 60 to 31,622,400 seconds.".into());
            return;
        }
        busy.set(true);
        let api = client.clone();
        spawn(async move {
            match api
                .save_workflow(
                    id(),
                    &SaveWorkflow {
                        revision,
                        definition,
                    },
                )
                .await
            {
                Ok(_) => ondone.call(()),
                Err(e) => error.set(e.to_string()),
            }
            busy.set(false);
        });
    };
    let mut selected_profile = None;
    let mut current_source = None;
    if let Some(Ok(p)) = &*sessions.read() {
        current_source = p
            .items
            .iter()
            .find(|s| s.value.id.to_string() == source())
            .cloned();
        selected_profile = current_source.as_ref().map(|s| s.value.profile_id);
    }
    let selected_template = templates
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .and_then(|items| {
            items
                .iter()
                .filter(|t| selected_profile.is_none_or(|profile| profile == t.profile_id))
                .find(|t| t.id == template())
                .cloned()
        });
    rsx! {form{class:"workflow-editor",onsubmit:save,
        h2{if revision.is_some(){"Edit workflow"}else{"New workflow"}}
        label{"Name" input{required:true,maxlength:"100",value:"{name}",oninput:move |e|name.set(e.value())}}
        label{"Source thread" select{required:true,value:"{source}",onchange:move |e|{source.set(e.value());template.set(String::new());},
            option{value:"","Choose a thread"}
            if !source().is_empty() && current_source.is_none(){option{value:"{source}","{source}"}}
            if let Some(Ok(p))=&*sessions.read(){for row in &p.items{option{key:"{row.id}",value:"{row.value.id}","{row.value.title} · {row.value.workspace}"}}}
        }}
        if let Some(Err(e))=&*sessions.read(){p{role:"alert","{e}"}}
        div{class:"workflow-actions",if cursor().is_some(){button{r#type:"button",onclick:move |_|cursor.set(None),"First threads"}}if let Some(Ok(p))=&*sessions.read() && let Some(next)=p.next.clone(){button{r#type:"button",onclick:move |_|cursor.set(Some(next.clone())),"More threads"}}}
        label{"Run in" select{aria_label:"Run in",value:"{target}",onchange:move |e|target.set(e.value()),
            option{value:"thread","Source thread"}option{value:"fresh","Fresh session on the source orchestrator"}option{value:"template","Fresh session on an on-demand orchestrator"}
        }}
        if target()=="template"{label{"On-demand orchestrator" select{aria_label:"On-demand orchestrator",required:true,value:"{template}",onchange:move |e|template.set(e.value()),option{value:"","Choose an on-demand orchestrator"}
            if let Some(Ok(items))=&*templates.read(){for t in items.iter().filter(|t|selected_profile.is_none_or(|profile|profile==t.profile_id)){option{key:"{t.id}",value:"{t.id}",{format_template_option(t)}}}}
        }}if let Some(chosen)=&selected_template{small{class:"workflow-template-meta",{format_template_metadata(chosen)}}}if let Some(Err(e))=&*templates.read(){p{role:"alert","{e}"}}}
        fieldset{legend{"Steps"}for (i,prompt) in steps().into_iter().enumerate(){div{key:"{i}",class:"workflow-step",
            label{"Step {i+1}" textarea{required:true,maxlength:"8192",rows:2,value:"{prompt}",oninput:move |e|steps.write()[i]=e.value()}}
            div{class:"workflow-actions",if i>0 {button{r#type:"button",aria_label:"Move step {i+1} up",onclick:move |_|steps.write().swap(i,i-1),"Move up"}}if steps().len()>1{button{r#type:"button",aria_label:"Remove step {i+1}",onclick:move |_|{steps.write().remove(i);},"Remove"}}}
        }}button{r#type:"button",disabled:steps().len()>=16,onclick:move |_|steps.write().push(String::new()),"Add step"}
            small{class:"workflow-meta",{"Webhook placeholders: {{webhook.event}}, {{webhook.delivery_id}}, {{webhook.body}}, {{webhook.json.<path>}}."}}
        }
        label{"Schedule" select{value:"{timing}",onchange:move |e|timing.set(e.value()),option{value:"manual","Manual only"}option{value:"once","Once"}option{value:"repeat","Repeat (interval)"}option{value:"cron","Cron (5-field)"}}}
        if timing()=="cron"{crate::cron_fields::CronFields{cron_expr,cron_tz}}
        else if timing()!="manual"{label{"First run · local time" input{required:true,r#type:"datetime-local",value:"{start}",oninput:move |e|start.set(e.value())}}}
        if timing()=="repeat"{label{"Repeat every (seconds)" input{r#type:"number",required:true,min:60,max:31_622_400,value:"{interval}",oninput:move |e|interval.set(e.value())}}}
        if !error().is_empty(){p{role:"alert","{error}"}}
        div{class:"workflow-actions",button{r#type:"submit",disabled:busy(),"Save workflow"}button{r#type:"button",disabled:busy(),onclick:move |_|ondone.call(()),"Cancel"}}
    }}
}

fn format_template_metadata(template: &WorkerTemplate) -> String {
    let summary = format_template_summary(template);
    match template
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(description) => format!("{summary} · {description}"),
        None => summary,
    }
}
