use crate::provider_form::ProviderForm;
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Provider, Versioned};
use gatehouse_wire::RequestId;

#[component]
pub fn Providers(
    client: Client,
    is_admin: bool,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.providers().await }
    });
    let mut editing = use_signal(|| None::<Versioned<Provider>>);
    use_effect(use_reactive!(|(route)| {
        if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route)
            .filter(|_| mochiba_webui_settings_core::record_page::is_editing(&route))
        {
            if id == "new" {
                if editing
                    .peek()
                    .as_ref()
                    .is_none_or(|record| record.revision != 0)
                {
                    editing.set(Some(Versioned {
                        revision: 0,
                        value: Provider {
                            is_destination_locked: false,
                            id: RequestId::new().to_string(),
                            label: String::new(),
                            kind: "anthropic_api".to_owned(),
                            enabled: true,
                            endpoint: None,
                            endpoints: vec![],
                            bedrock: None,
                            models: vec![],
                        },
                    }));
                }
            } else if let Some(Ok(records)) = &*rows.read_unchecked() {
                editing.set(
                    records
                        .iter()
                        .find(|record| record.value.id == *id)
                        .cloned(),
                );
            }
        } else {
            editing.set(None);
        }
    }));
    if let mochiba_webui_settings_core::navigation::Route::Record { id, .. } = &route
        && id != "new"
    {
        return match &*rows.read_unchecked() {
            Some(Ok(items)) => match items.iter().find(|row| row.value.id == *id) {
                Some(row) => {
                    let mut fields = vec![
                        (
                            "Type".to_owned(),
                            mochiba_webui_settings_core::shared::provider_kind(&row.value.kind)
                                .into(),
                        ),
                        (
                            "Status".to_owned(),
                            if row.value.enabled {
                                "Enabled"
                            } else {
                                "Disabled"
                            }
                            .into(),
                        ),
                    ];
                    if let Some(bedrock) = &row.value.bedrock {
                        fields.push(("AWS region".to_owned(), bedrock.region.clone()));
                        if let Some(url) = &bedrock.endpoint {
                            fields.push(("Bedrock endpoint".to_owned(), url.clone()));
                        }
                    } else {
                        fields.push((
                            "API endpoints".to_owned(),
                            row.value
                                .endpoints
                                .iter()
                                .map(|v| format!("{:?}: {}", v.protocol, v.url))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        ));
                    }
                    fields.push((
                        "Fallback models".to_owned(),
                        row.value
                            .models
                            .iter()
                            .map(|v| v.id.clone())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ));
                    rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:row.value.label.clone(),page:"providers".to_owned(),id:id.clone(),can_edit:is_admin,onnavigate,fields}}
                }
                None => rsx! {p{role:"alert","Provider unavailable."}},
            },
            Some(Err(error)) => rsx! {p{role:"alert","{error}"}},
            None => rsx! {p{role:"status","Loading provider…"}},
        };
    }
    rsx! {
        div{class:"settings-heading",h2{if editing().is_some(){"Configure provider"}else{"Providers"}}
            if is_admin && editing().is_none(){button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"providers".to_owned(),id:"new".to_owned()}),"New provider"}}
        }
        p{"A provider describes a service. Accounts choose the credentials used with that service."}
        if let Some(record)=editing(){if is_admin{ProviderForm{key:"{record.value.id}-{record.revision}",client:client.clone(),record,ondone:move |id|{editing.set(None);let next=mochiba_webui_settings_core::management_drafts::finish_connection(&mut drafts.write(),mochiba_webui_settings_core::management_drafts::ConnectionKind::Provider,Some(id)).unwrap_or(mochiba_webui_settings_core::navigation::Route::Page("providers".to_owned()));onnavigate.call(next);rows.restart();},oncancel:move |()|{let next=mochiba_webui_settings_core::management_drafts::finish_connection(&mut drafts.write(),mochiba_webui_settings_core::management_drafts::ConnectionKind::Provider,None).unwrap_or(mochiba_webui_settings_core::navigation::Route::Page("providers".to_owned()));onnavigate.call(next);}}}else{p{role:"alert","Administrator access is required to edit providers."}}}
        else if matches!(route,mochiba_webui_settings_core::navigation::Route::Record{..}){p{role:"status",if rows.read_unchecked().is_none(){"Loading configuration…"}else{"This configuration is unavailable or you no longer have access."}}button{onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("providers".to_owned())),"Back to list"}}
        else {match &*rows.read_unchecked(){
            None=>rsx!{p{"Loading providers…"}},
            Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{onclick:move |_|rows.restart(),"Retry"}},
            Some(Ok(records))=>rsx!{
                if records.is_empty(){p{class:"settings-empty","No providers configured. Add a subscription provider or an API service, then create a credential account."}}
                ul{class:"settings-list",for row in records{mochiba_webui_settings_core::record_page::RecordLink{title:row.value.label.clone(),subtitle:format!("{} · {}",mochiba_webui_settings_core::shared::provider_kind(&row.value.kind),if row.value.enabled{"Enabled"}else{"Disabled"}),route:mochiba_webui_settings_core::navigation::Route::Record{page:"providers".to_owned(),id:row.value.id.clone()},onnavigate}}}

                div{class:"settings-actions",mochiba_webui_settings_core::shared::SetupLink{page:"accounts",label:"Set up provider accounts"}}
            }
        }}
    }
}
