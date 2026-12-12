use crate::allowance::AccountUsage;
use crate::format::source_name;
use crate::observations::{Estimate, Stream, TokenSummary};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, ObservedCounter, ObservedTokens, SessionUsage, UsageCoverage};
use gatehouse_wire::SessionId;

#[component]
pub fn Usage(client: Client, session: SessionId) -> Element {
    let mut selected = use_signal(String::new);
    let api = client.clone();
    let mut cards = use_resource(move || {
        let api = api.clone();
        async move { api.ratecards().await }
    });
    let mut usage = use_resource(move || {
        let api = client.clone();
        let card = selected();
        async move {
            api.session_usage(session, (!card.is_empty()).then_some(card.as_str()))
                .await
        }
    });
    let estimate_label = if selected().is_empty() {
        "No estimate".into()
    } else {
        usage
            .read()
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map_or_else(|| "Loading…".into(), estimate_label)
    };
    rsx! {section{class:"usage usage-panel",
        style{ {include_str!("style.css")} }
        div{class:"usage-heading",h2{"Session usage"}
            button{aria_label:"Refresh usage",title:"Refresh usage",onclick:move |_|{usage.restart();cards.restart();},
                svg{width:"16",height:"16",view_box:"0 0 24 24",fill:"none",stroke:"currentColor",stroke_width:"1.6","aria-hidden":"true",path{d:"M20 7v5h-5M20 12a8 8 0 1 0-2 5"}}
            }
        }
        match usage.read().as_ref(){
            None=>rsx!{p{role:"status","Loading usage…"}},
            Some(Err(error))=>rsx!{p{role:"alert",class:"error","{error}"}button{onclick:move |_|usage.restart(),"Retry usage"}},
            Some(Ok(value))=>rsx!{
                if let Some(account)=&value.account_label{p{class:"usage-account-label","{account}"}}
                if value.is_truncated{p{role:"status",class:"usage-notice","Showing the first 10,000 stored events. These totals do not cover the whole session."}}
                if !value.has_observations && value.summary.reports==0{p{class:"usage-notice","Coverage: unavailable. No token observations have been reported yet. Missing counters are unknown, not zero."}}
                else if value.coverage==UsageCoverage::Partial{p{class:"usage-notice","Coverage: partial. Some intervals, counters, or events are missing from this summary."}}
                Totals{value:value.clone()}
                details{class:"usage-disclosure usage-allowances",open:true,summary{span{"Subscription allowance"}}
                    if value.account_observations.is_empty(){p{"The harness has not reported subscription allowance."}}
                    else{p{class:"usage-caption","Account-wide, including other sessions."}for (index,account) in value.account_observations.iter().enumerate(){AccountUsage{key:"{index}",value:account.clone()}}}
                }
            },
        }
        details{class:"usage-disclosure usage-estimates",summary{span{"Internal estimate"}small{"{estimate_label}"}}
            p{"Internal estimates do not represent a provider bill."}
            label{class:"usage-rate-card","Rate card"
                select{aria_label:"Usage rate card",value:selected(),disabled:cards.read().is_none(),onchange:move |event|selected.set(event.value()),
                    option{value:"",selected:selected().is_empty(),"No estimate"}
                    if let Some(Ok(rows))=&*cards.read_unchecked(){for row in rows{option{key:"{row.id}",value:row.id.clone(),selected:selected()==row.id,"{row.value.revision} · {row.value.unit}"}}}
                }
            }
            a{href:"/settings/ratecards",target:"_blank",rel:"noopener","Manage rate cards"}
            if let Some(Err(error))=&*cards.read_unchecked(){p{role:"alert",class:"error","{error}"}button{onclick:move |_|cards.restart(),"Retry rate cards"}}
            if let Some(Ok(value))=usage.read().as_ref(){Estimates{value:value.clone()}}
        }
        if let Some(Ok(value))=usage.read().as_ref(){
            if !value.summary.streams.is_empty(){details{class:"usage-disclosure usage-counter-reports",summary{span{"Inspect counter reports"}small{if value.summary.reports==1{"1 report"}else{"{value.summary.reports} reports"}}}
                for (index,stream) in value.summary.streams.iter().enumerate(){Stream{key:"{index}",stream:stream.clone(),unit:value.ratecard.as_ref().map(|card|card.value.unit.clone())}}
            }}
        }
    }}
}
#[component]
fn Totals(value: SessionUsage) -> Element {
    rsx! {
        for total in &value.summary.final_scope_totals {
            article{class:"usage-observation usage-total",h3{"{source_name(total.source)} reported totals"}
                TokenSummary{tokens:total.tokens.clone()}
                details{class:"usage-disclosure usage-counting",summary{"How tokens are counted"}
                    p{"{total.scopes} final turn or step scopes, counted once each."}
                    p{"Absolute provider reports. Initial cumulative reports are not treated as billable increases. Token categories may overlap."}
                }
            }
        }
        if value.summary.final_scope_totals.is_empty(){
            for (index,stream) in value.summary.streams.iter().enumerate(){
                article{class:"usage-observation usage-total",key:"{index}",h3{"{source_name(stream.source)} latest report"}
                    TokenSummary{tokens:ObservedTokens{input:reported(stream.reported.input),output:reported(stream.reported.output),cache_read:reported(stream.reported.cache_read),cache_write:reported(stream.reported.cache_write),reasoning:reported(stream.reported.reasoning)}}
                    p{class:"usage-caption","Latest absolute counters for this source and scope."}
                }
            }
        }
    }
}
#[component]
fn Estimates(value: SessionUsage) -> Element {
    rsx! {
        if let Some(card)=&value.ratecard{
            p{"Estimate uses {card.value.revision} (saved version {card.revision}) for all observed usage."}
            for total in &value.summary.final_scope_totals{
                h3{"{source_name(total.source)} completed turns/steps"}
                Estimate{estimate:total.estimate.clone(),error:total.pricing_error.clone(),unit:Some(card.value.unit.clone())}
            }
            if value.summary.final_scope_totals.is_empty(){for (index,stream) in value.summary.streams.iter().enumerate(){
                div{key:"{index}",h3{"{source_name(stream.source)} observed increases"}
                    Estimate{estimate:stream.estimate.clone(),error:stream.pricing_error.clone(),unit:Some(card.value.unit.clone())}
                }
            }}
        }
        dl{class:"usage-token-rows usage-provider-charge",dt{"Provider charge"}dd{"Not reported"}}
    }
}
fn reported(known: Option<u64>) -> ObservedCounter {
    ObservedCounter {
        known,
        missing_intervals: 0,
    }
}

fn estimate_label(value: &SessionUsage) -> String {
    let Some(card) = &value.ratecard else {
        return "No estimate".into();
    };
    if !value.has_observations && value.summary.reports == 0 {
        return "Unavailable".into();
    }
    let entries = if value.summary.final_scope_totals.is_empty() {
        value
            .summary
            .streams
            .iter()
            .map(|stream| (&stream.estimate, &stream.pricing_error))
            .collect::<Vec<_>>()
    } else {
        value
            .summary
            .final_scope_totals
            .iter()
            .map(|total| (&total.estimate, &total.pricing_error))
            .collect::<Vec<_>>()
    };
    if entries.iter().any(|(_, error)| error.is_some()) {
        return "Check rates".into();
    }
    let [(Some(estimate), _)] = entries.as_slice() else {
        return if entries.len() > 1 {
            "By source"
        } else {
            "Unknown"
        }
        .into();
    };
    let mut label = estimate.known.map_or_else(
        || "Unknown".into(),
        |value| format!("{} {}", crate::format::money(value), card.value.unit),
    );
    if estimate.missing_intervals > 0 {
        label.push_str(" · Partial");
    }
    label
}
