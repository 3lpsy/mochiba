use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Rate, RateCard, Revision};
use gatehouse_wire::RequestId;
use std::collections::BTreeMap;

#[component]
pub fn RateCards(
    client: Client,
    is_admin: bool,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.ratecards().await }
    });
    let fresh = use_signal(|| Document {
        id: RequestId::new().to_string(),
        revision: 0,
        value: RateCard {
            revision: String::new(),
            unit: "USD".to_owned(),
            rates: vec![],
        },
    });
    if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route) {
        let row = if id == "new" {
            Some(fresh())
        } else {
            rows.read_unchecked()
                .as_ref()
                .and_then(|v| v.as_ref().ok())
                .and_then(|rows| rows.iter().find(|r| r.id == id))
                .cloned()
        };
        let Some(row) = row else {
            return rsx! {p{role:"status",if rows.read_unchecked().is_none(){"Loading rate card…"}else{"Rate card unavailable."}}};
        };
        if mochiba_webui_settings_core::record_page::is_editing(&route) {
            if !is_admin {
                return rsx! {p{role:"alert","Administrator access is required to manage rate cards."}};
            }
            return rsx! {div{key:"{id}",h2{if id=="new"{"New rate card"}else{"Edit rate card"}}RateCardForm{client,record:row,ondone:move |()|{rows.restart();onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("ratecards".to_owned()));},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("ratecards".to_owned()))}}};
        }
        let mut fields = vec![
            ("Unit".to_owned(), row.value.unit.clone()),
            ("Saved version".to_owned(), row.revision.to_string()),
        ];
        fields.extend(row.value.rates.iter().map(|rate| {
            (
                rate.category.replace('_', " "),
                format!(
                    "{} {} per 1 million tokens",
                    rate.micro_units_per_token, row.value.unit
                ),
            )
        }));
        return rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:row.value.revision.clone(),page:"ratecards".to_owned(),id:row.id.clone(),can_edit:is_admin,onnavigate,fields}};
    }
    rsx! {div{class:"settings-heading",h2{"Rate Cards"}if is_admin{button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"ratecards".to_owned(),id:"new".to_owned()}),"New rate card"}}}p{"Internal estimates for provider tokens and self-hosted compute. Estimates are separate from provider bills."}
        match &*rows.read_unchecked(){None=>rsx!{p{"Loading rate cards…"}},Some(Err(error))=>rsx!{p{role:"alert","{error}"}button{onclick:move |_|rows.restart(),"Retry"}},Some(Ok(items))=>rsx!{if items.is_empty(){p{class:"settings-empty","No rate cards configured."}}ul{class:"settings-list",for row in items{mochiba_webui_settings_core::record_page::RecordLink{title:row.value.revision.clone(),subtitle:format!("{} · {} rate categories",row.value.unit,row.value.rates.len()),route:mochiba_webui_settings_core::navigation::Route::Record{page:"ratecards".to_owned(),id:row.id.clone()},onnavigate}}}}}
    }
}
#[component]
fn RateCardForm(
    client: Client,
    record: Document<RateCard>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let key = if record.revision == 0 {
        "new".to_owned()
    } else {
        record.id.clone()
    };
    let cached = drafts.peek().ratecards.get(&key).cloned();
    let initial = use_hook(move || {
        cached.unwrap_or_else(
            || mochiba_webui_settings_core::management_drafts::RateCardDraft {
                rates: rate_text(&record.value),
                baseline: record.value.clone(),
                record,
            },
        )
    });
    let record = initial.record;
    let baseline = initial.baseline;
    let original = record.value.clone();
    let mut version = use_signal(move || original.revision);
    let original = record.value.clone();
    let mut unit = use_signal(move || original.unit);
    let mut rates = use_signal(move || initial.rates);
    let cache_key = key.clone();
    let source = record.clone();
    let comparison = baseline.clone();
    use_effect(move || {
        let mut record = source.clone();
        record.value.revision = version();
        record.value.unit = unit();
        drafts.write().ratecards.insert(
            cache_key.clone(),
            mochiba_webui_settings_core::management_drafts::RateCardDraft {
                record,
                baseline: comparison.clone(),
                rates: rates(),
            },
        );
    });
    let cancel_key = key.clone();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let dirty = version() != baseline.revision
        || unit() != baseline.unit
        || rates() != rate_text(&baseline);
    rsx! {form{onsubmit:move |event|{event.prevent_default();if busy(){return;}let parsed=rates().into_iter().filter(|(_,value)|!value.trim().is_empty()).map(|(category,value)|value.parse::<u64>().map(|micro_units_per_token|Rate{category,micro_units_per_token})).collect::<Result<Vec<_>,_>>();let Ok(rates)=parsed else{error.set("Use whole nonnegative rates per one million tokens.".to_owned());return;};if rates.is_empty(){error.set("Add at least one rate. Empty categories are excluded; zero is an explicit free rate.".to_owned());return;}let request=Revision{expected_revision:(record.revision>0).then_some(record.revision),value:RateCard{revision:version(),unit:unit(),rates}};let api=client.clone();let save_key=key.clone();let path=format!("/api/v1/ratecards/{}",record.id);busy.set(true);spawn(async move{match api.put::<Document<RateCard>>(&path,&request).await{Ok(_)=>{drafts.write().ratecards.remove(&save_key);ondone.call(());},Err(failure)=>error.set(failure.to_string())}busy.set(false);});},
        fieldset{class:"management-fields full",disabled:busy(),
            label{"Version label" input{aria_label:"Rate card version",required:true,maxlength:128,value:version(),placeholder:"internal-compute-v1",oninput:move |e|version.set(e.value())}}
            label{"Currency or unit" input{aria_label:"Rate card unit",required:true,maxlength:128,value:unit(),placeholder:"USD or compute-credit",oninput:move |e|unit.set(e.value())}}
            p{class:"full muted","Use letters, numbers, dots, underscores, hyphens, or slashes for labels and units."}
            fieldset{class:"full",legend{"Rates per 1 million tokens"}for (category,label) in [("input","Input"),("uncached_input","Uncached input"),("output","Output"),("cache_read","Cache read"),("cache_write","Cache write"),("reasoning","Reasoning")]{label{"{label}" input{r#type:"number",min:0,step:1,aria_label:format!("{label} rate"),value:rates.read().get(category).cloned().unwrap_or_default(),oninput:move |e|{if e.value().is_empty(){rates.write().remove(category);}else{rates.write().insert(category.into(),e.value());}}}}}}
            p{class:"full muted","Rates use whole units per million tokens. For fractional currency rates, choose a smaller unit, such as USD-cent: 25 means 0.25 USD per million tokens."}
            p{class:"full muted","Choose either input or uncached input. If pricing cache separately, use uncached input. Do not price reasoning separately when it is included in output. Overlapping estimates are rejected."}
        }
        div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save rate card"}mochiba_webui_settings_core::shared::CancelEdit{dirty,disabled:busy(),oncancel:move |()|{drafts.write().ratecards.remove(&cancel_key);oncancel.call(());}}}
        mochiba_webui_settings_core::shared::Notice{message:error()}
    }}
}

fn rate_text(card: &RateCard) -> BTreeMap<String, String> {
    card.rates
        .iter()
        .map(|rate| {
            (
                rate.category.clone(),
                rate.micro_units_per_token.to_string(),
            )
        })
        .collect()
}
