use super::format::{count, money, observed};
use dioxus::prelude::*;
use gatehouse_webui_api::{ObservedCounter, ObservedTokens, UsageStream};

#[component]
pub(super) fn TokenRows(tokens: ObservedTokens) -> Element {
    rsx! {dl{class:"usage-token-rows",
        for (label,counter) in [("Input tokens",tokens.input),("Output tokens",tokens.output),("Cache read",tokens.cache_read),("Cache write",tokens.cache_write),("Reasoning",tokens.reasoning)] {
            dt{"{label}"}dd{{observed(&counter)}}
        }
    }}
}
#[component]
pub(super) fn TokenSummary(tokens: ObservedTokens) -> Element {
    let partial = [
        &tokens.input,
        &tokens.output,
        &tokens.cache_read,
        &tokens.cache_write,
        &tokens.reasoning,
    ]
    .iter()
    .filter(|counter| counter.missing_intervals > 0)
    .count();
    rsx! {
        div{class:"usage-key-metrics",
            for (label,counter) in [("Input tokens",tokens.input.clone()),("Output tokens",tokens.output.clone())] {
                div{span{class:"usage-caption","{label}"}strong{{count(counter.known)}}
                    if counter.missing_intervals>0 {small{class:"usage-partial","Partial coverage"}}
                }
            }
        }
        details{class:"usage-disclosure usage-token-details",summary{span{"Token details"}
            if partial>0{small{class:"usage-partial",if partial==1{"1 partial counter"}else{"{partial} partial counters"}}}
        }TokenRows{tokens}}
    }
}
#[component]
pub(super) fn Estimate(
    estimate: Option<ObservedCounter>,
    error: Option<String>,
    unit: Option<String>,
) -> Element {
    rsx! {
        if let Some(error)=error {p{role:"alert",class:"error","{error}"}}
        else if let (Some(estimate),Some(unit))=(estimate,unit) {
            p{class:"internal-estimate",strong{{estimate.known.map_or_else(||"Unknown".to_owned(),money)}} " {unit}"
                if estimate.missing_intervals>0{small{class:"usage-partial","Partial coverage"}}
            }
        }
    }
}
#[component]
pub(super) fn Stream(stream: UsageStream, unit: Option<String>) -> Element {
    let source = super::format::source_name(stream.source);
    rsx! {article{class:"usage-observation usage-stream",h3{"{source} usage"}
        p{"Latest report: input " {count(stream.reported.input)} " · output " {count(stream.reported.output)} " · cache read " {count(stream.reported.cache_read)} " · cache write " {count(stream.reported.cache_write)}}
        h4{"Observed increases"}TokenRows{tokens:stream.tokens.clone()}
        if stream.baseline_reports>0{p{"Cumulative baselines are excluded. Usage before each baseline is unknown."}}
        if stream.invalid_intervals>0{p{role:"status","A counter decreased without a matching reset. That interval is excluded; coverage is incomplete."}}
        if stream.is_cache_included_in_input{p{"Cache is included in input; do not add the counters together."}}
        if stream.is_reasoning_included_in_output{p{"Reasoning is included in output."}}
        Estimate{estimate:stream.estimate,error:stream.pricing_error,unit}
        details{class:"usage-disclosure",summary{"Counter provenance"}
            p{class:"counter-scope","{stream.scope_id}"}
            small{if stream.reports==1{"1 report"}else{"{stream.reports} reports"}" · Independent sources and scopes are shown separately to avoid double counting."}
        }
    }}
}
