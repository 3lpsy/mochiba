use super::format::{count, percentage, reset_time};
use dioxus::prelude::*;
use gatehouse_wire::{AccountUsageObservation, AccountUsageState};

#[component]
pub(super) fn AccountUsage(value: AccountUsageObservation) -> Element {
    rsx! {section{class:"account-usage",
        match value.state {
            AccountUsageState::Available=>rsx!{},
            AccountUsageState::Stale=>rsx!{p{role:"status","These allowance reports are stale."}},
            AccountUsageState::Unavailable=>rsx!{p{role:"status","Subscription allowance is unavailable."}},
            AccountUsageState::AuthenticationRequired=>rsx!{p{role:"status","Sign in to this account to refresh its subscription allowance."}},
        }
        for window in value.windows {
            div{class:"usage-window",
                div{class:"usage-window-heading",strong{{window.name.replace('_'," ")}}
                    span{if window.unit=="basis_points" {{window.used.map_or_else(||"Unknown".into(),|used|format!("{} used",percentage(used)))}}else{"{count(window.used)} / {count(window.allowance)} {window.unit}"}}
                }
                if window.unit=="basis_points" {if let Some(used)=window.used{progress{aria_label:format!("{} used",window.name.replace('_'," ")),max:10000,value:used.min(10000)}}}
                if let Some(remaining)=window.remaining {small{if window.unit=="basis_points" {"{percentage(remaining)} remaining"}else{"{count(Some(remaining))} {window.unit} remaining"}}}
                small{if let Some(reset)=window.resets_at_unix_ms{"Resets: {reset_time(reset)}"}else{"Reset time unknown"}}
            }
        }
        details{class:"usage-disclosure usage-observed-at",summary{"Report details"}
            p{"Observed: {reset_time(value.observed_at_unix_ms)}"}
            p{class:"counter-scope","Account: {value.account_ref}"}
            p{"Adapter: {value.adapter_revision}"}
        }
    }}
}
