use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Revision};
use gatehouse_wire::{
    NotificationEvent, NotificationMethod, NotificationRequest, NotificationRule,
    NotificationSettings,
};
use std::collections::{BTreeMap, BTreeSet};

#[component]
pub(super) fn RuleEditor(
    client: Client,
    settings: NotificationSettings,
    destination: String,
    existing: Option<NotificationRule>,
    onchange: EventHandler<()>,
) -> Element {
    let enabled = existing.is_some();
    let is_available = settings.destinations.contains(&destination);
    let mut events = use_signal(|| {
        existing.as_ref().map_or_else(
            || BTreeSet::from([NotificationEvent::Approval]),
            |r| r.events.clone(),
        )
    });
    let initial = existing.map_or(NotificationRequest::Ntfy, |r| r.request);
    let mut is_http = use_signal(|| matches!(initial, NotificationRequest::Http { .. }));
    let (http_method, content, header_map, template) = match initial {
        NotificationRequest::Ntfy => (
            NotificationMethod::Post,
            "application/json".into(),
            BTreeMap::new(),
            r#"{"event":"{{event}}","session":"{{session}}"}"#.into(),
        ),
        NotificationRequest::Http {
            method,
            content_type,
            headers,
            body,
        } => (method, content_type, headers, body),
    };
    let mut method = use_signal(|| http_method);
    let mut content_type = use_signal(|| content);
    let mut headers = use_signal(|| {
        header_map
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n")
    });
    let mut body = use_signal(|| template);
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let mut persist = move |remove: bool| {
        if busy() {
            return;
        }
        let mut rules = settings.rules.clone();
        rules.retain(|r| r.destination != destination);
        if !remove {
            if events.read().is_empty() {
                message.set("Select at least one event.".into());
                return;
            }
            let request = if is_http() {
                let Ok(custom) = parse_headers(&headers()) else {
                    message.set("Enter one X-Header: value per line.".into());
                    return;
                };
                NotificationRequest::Http {
                    method: method(),
                    content_type: content_type(),
                    headers: custom,
                    body: body(),
                }
            } else {
                NotificationRequest::Ntfy
            };
            rules.push(NotificationRule {
                destination: destination.clone(),
                events: events(),
                request,
            });
        }
        let client = client.clone();
        let revision = settings.revision;
        busy.set(true);
        spawn(async move {
            match client
                .save_notifications(&Revision {
                    expected_revision: revision,
                    value: rules,
                })
                .await
            {
                Ok(_) => onchange.call(()),
                Err(e) => message.set(e.to_string()),
            }
            busy.set(false);
        });
    };
    let mut remove = persist.clone();
    rsx! {form{onsubmit:move |e|{e.prevent_default();persist(false);},
        fieldset{class:"management-fields full",disabled:busy() || !is_available,
            label{class:"full","Delivery",select{value:if is_http(){"http"}else{"ntfy"},onchange:move |e|is_http.set(e.value()=="http"),option{value:"ntfy","ntfy"}option{value:"http","HTTP request"}}}
            div{class:"full",h4{"Events"} for event in NotificationEvent::ALL {label{class:"choice-row",input{r#type:"checkbox",checked:events.read().contains(&event),onchange:move |e|{if e.checked(){events.write().insert(event);}else{events.write().remove(&event);}}}{event.label()}}}}
            if is_http(){
                label{"Method" select{value:format!("{:?}",method()),onchange:move |e|method.set(match e.value().as_str(){"Put"=>NotificationMethod::Put,"Patch"=>NotificationMethod::Patch,_=>NotificationMethod::Post}),for (key,label) in [("Post","POST"),("Put","PUT"),("Patch","PATCH")]{option{value:key,"{label}"}}}}
                label{"Content type" select{value:content_type(),onchange:move |e|content_type.set(e.value()),option{"application/json"}option{"text/plain"}}}
                label{class:"full","Headers" textarea{rows:2,value:headers(),placeholder:"X-Source: Mochiba",oninput:move |e|headers.set(e.value())}}
                label{class:"full","Request body" textarea{rows:3,value:body(),maxlength:8192,oninput:move |e|body.set(e.value())}}
                small{class:"full",{"Available fields: {{event}}, {{session}}, {{sequence}}."}}
            }
        }
        div{class:"settings-actions",button{class:"primary",r#type:"submit",disabled:busy() || !is_available,"Save notifications"} if enabled {button{r#type:"button",disabled:busy(),onclick:move |_|remove(true),"Disable destination"}}}
        if !message().is_empty(){p{role:"alert","{message}"}}
    }}
}

fn parse_headers(value: &str) -> Result<BTreeMap<String, String>, ()> {
    value
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|line| {
            let (name, val) = line.split_once(':').ok_or(())?;
            Ok((name.trim().to_owned(), val.trim().to_owned()))
        })
        .collect()
}
