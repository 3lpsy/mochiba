//! Inline quick-action popovers (Allow, Deny, Bind Credential) for one traffic row.

use dioxus::prelude::*;
use gatehouse_wire::{InjectionPlacement, is_valid_credential_slot};

use crate::state_format::QuickRuleAction;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowPopover {
    None,
    Allow,
    Deny,
    BindCredential,
}

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

#[component]
pub(super) fn QuickRulePopover(
    kind: RowPopover,
    event_id: String,
    host: String,
    port: u16,
    busy: bool,
    can_session_mutate: bool,
    can_promote_policy: bool,
    available_policies: Vec<(String, String)>,
    mut selected_policy_id: Signal<String>,
    known_slots: Vec<String>,
    mut slot_name: Signal<String>,
    mut placement_kind: Signal<String>,
    mut header_name: Signal<String>,
    mut header_prefix: Signal<String>,
    on_apply: EventHandler<(QuickRuleAction, bool)>,
    on_close: EventHandler<()>,
) -> Element {
    if kind == RowPopover::None {
        return rsx! {};
    }
    let has_policy_target = can_promote_policy
        && (available_policies.is_empty() || !selected_policy_id().trim().is_empty());
    let policy_picker = if can_promote_policy && !available_policies.is_empty() {
        Some(rsx! {
            select {
                aria_label: "Target network policy",
                value: selected_policy_id(),
                onchange: move |ev| selected_policy_id.set(ev.value()),
                for (pid, label) in available_policies.iter() {
                    option { key: "{pid}", value: "{pid}", selected: selected_policy_id() == *pid, "{label}" }
                }
            }
        })
    } else {
        None
    };

    let on_key = move |ev: KeyboardEvent| {
        if ev.key() == Key::Escape {
            ev.prevent_default();
            on_close.call(());
        }
    };

    match kind {
        RowPopover::None => rsx! {},
        RowPopover::Allow => rsx! {
            div { class: "egress-quick-popover", onkeydown: on_key,
                span { "Allow {host}:{port}" }
                div { class: "egress-quick-popover-row",
                    if can_session_mutate {
                        button {
                            r#type: "button",
                            class: "primary",
                            disabled: busy,
                            onclick: move |_| on_apply.call((QuickRuleAction::Allow, false)),
                            "Allow for this session"
                        }
                    }
                    {policy_picker}
                    if has_policy_target {
                        button {
                            r#type: "button",
                            class: if can_session_mutate { "" } else { "primary" },
                            disabled: busy,
                            onclick: move |_| on_apply.call((QuickRuleAction::Allow, true)),
                            "Add to policy"
                        }
                    }
                    button { r#type: "button", class: "subtle", onclick: move |_| on_close.call(()), "Cancel" }
                }
            }
        },
        RowPopover::Deny => rsx! {
            div { class: "egress-quick-popover", onkeydown: on_key,
                span { "Deny {host}:{port}" }
                div { class: "egress-quick-popover-row",
                    if can_session_mutate {
                        button {
                            r#type: "button",
                            class: "danger",
                            disabled: busy,
                            onclick: move |_| on_apply.call((QuickRuleAction::Deny, false)),
                            "Deny for this session"
                        }
                    }
                    {policy_picker}
                    if has_policy_target {
                        button {
                            r#type: "button",
                            class: "danger",
                            disabled: busy,
                            onclick: move |_| on_apply.call((QuickRuleAction::Deny, true)),
                            "Add deny rule to policy"
                        }
                    }
                    button { r#type: "button", class: "subtle", onclick: move |_| on_close.call(()), "Cancel" }
                }
            }
        },
        RowPopover::BindCredential => {
            let slot_ok = is_valid_credential_slot(slot_name().trim());
            let header_ok =
                placement_kind() != "header" || is_valid_header_name(header_name().trim());
            let can_submit = !busy && slot_ok && header_ok;
            let list_id = format!("monitor-slots-{event_id}");
            let make_action = move || {
                let placement = match placement_kind().as_str() {
                    "header" => {
                        let prefix = header_prefix();
                        InjectionPlacement::Header {
                            name: header_name().trim().to_owned(),
                            prefix: (!prefix.is_empty()).then_some(prefix),
                        }
                    }
                    "git_ssh_agent" => InjectionPlacement::GitSshAgent,
                    _ => InjectionPlacement::Bearer,
                };
                QuickRuleAction::BindCredential {
                    slot: slot_name().trim().to_owned(),
                    placement,
                }
            };
            rsx! {
                div { class: "egress-quick-popover", onkeydown: on_key,
                    span { "Intercept and inject credential for {host}:{port}" }
                    div { class: "egress-quick-popover-row",
                        input {
                            aria_label: "Credential slot",
                            placeholder: "credential_slot",
                            list: "{list_id}",
                            value: slot_name(),
                            oninput: move |ev| slot_name.set(ev.value()),
                        }
                        if !known_slots.is_empty() {
                            datalist { id: "{list_id}",
                                for candidate in known_slots.iter() {
                                    option { value: "{candidate}" }
                                }
                            }
                        }
                        select {
                            aria_label: "Injection placement",
                            value: placement_kind(),
                            onchange: move |ev| placement_kind.set(ev.value()),
                            option { value: "bearer", "Authorization: Bearer" }
                            option { value: "header", "Custom HTTP header" }
                            option { value: "git_ssh_agent", "Git SSH agent" }
                        }
                        if placement_kind() == "header" {
                            input {
                                aria_label: "Header name",
                                placeholder: "Authorization or x-api-key",
                                value: header_name(),
                                oninput: move |ev| header_name.set(ev.value()),
                            }
                            input {
                                aria_label: "Header prefix (optional)",
                                placeholder: "Prefix (e.g. token )",
                                value: header_prefix(),
                                oninput: move |ev| header_prefix.set(ev.value()),
                            }
                        }
                    }
                    div { class: "egress-quick-popover-row",
                        if can_session_mutate {
                            button {
                                r#type: "button",
                                class: "primary",
                                disabled: !can_submit,
                                onclick: move |_| on_apply.call((make_action(), false)),
                                "Inject for session"
                            }
                        }
                        {policy_picker}
                        if has_policy_target {
                            button {
                                r#type: "button",
                                class: if can_session_mutate { "" } else { "primary" },
                                disabled: !can_submit,
                                onclick: move |_| on_apply.call((make_action(), true)),
                                "Add inject rule to policy"
                            }
                        }
                        button { r#type: "button", class: "subtle", onclick: move |_| on_close.call(()), "Cancel" }
                    }
                }
            }
        }
    }
}
