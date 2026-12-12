//! Single ordered egress rule editor keyed by stable `rule.id` with compact collapsed summary.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Document, Profile};
use gatehouse_wire::{EgressSimulateRequest, PathPattern, PlaceholderFormat, ServiceProtocol};

use super::git_ssh_fields::GitSshRuleFields;
use super::model::{protocol, protocol_name};
use super::rule_draft::{ALL_HTTP_METHODS, EgressRuleDraft, reorder_rules};
use super::slot_drawer::{ALL_PLACEHOLDER_FORMATS, SlotPicker, placeholder_format_label};

fn action_badge(action_kind: &str, protocol: ServiceProtocol) -> (&'static str, &'static str) {
    match action_kind {
        "deny" => ("Denied", "verdict-denied"),
        "prompt" => ("Prompted", "verdict-prompted"),
        "inject" if protocol == ServiceProtocol::GitSsh => ("Git SSH", "verdict-git-ssh"),
        "inject" => ("Injected", "verdict-injected"),
        _ => ("Allowed", "verdict-allowed"),
    }
}

fn protocol_display(proto: ServiceProtocol) -> &'static str {
    match proto {
        ServiceProtocol::Https => "HTTPS",
        ServiceProtocol::Http => "HTTP",
        ServiceProtocol::Wss => "WSS",
        ServiceProtocol::Ws => "WS",
        ServiceProtocol::GitSsh => "Git SSH",
        ServiceProtocol::Socks5 => "SOCKS5",
        ServiceProtocol::Tcp => "TCP",
    }
}

fn collapsed_summary(row: &EgressRuleDraft) -> String {
    let dest = if row.destination.trim().is_empty() {
        "unassigned".to_owned()
    } else if row.dest_kind == "subdomains" {
        format!("*.{}", row.destination.trim())
    } else {
        row.destination.trim().to_owned()
    };
    let ports = row.ports.trim();
    let mut segments = vec![if ports.is_empty() {
        dest
    } else {
        format!("{dest}:{ports}")
    }];
    if !row.methods.is_empty() {
        let m = row
            .methods
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join("/");
        segments.push(m);
    }
    if !row.paths.is_empty() {
        let p = row
            .paths
            .iter()
            .take(2)
            .map(|pat| match pat {
                PathPattern::Prefix { value }
                | PathPattern::Glob { value }
                | PathPattern::Exact { value } => value.as_str(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        if row.paths.len() > 2 {
            segments.push(format!("{p} (+{})", row.paths.len() - 2));
        } else {
            segments.push(p);
        }
    }
    if row.action_kind == "inject" && !row.credential_slot.trim().is_empty() {
        segments.push(format!("slot:{}", row.credential_slot.trim()));
    }
    segments.join(" · ")
}

#[component]
pub(super) fn EgressRuleRow(
    client: Client,
    rule_id: String,
    index: usize,
    total: usize,
    allow_reorder: bool,
    mut rules: Signal<Vec<EgressRuleDraft>>,
    mut dragged_index: Signal<Option<usize>>,
    credentials: Vec<CredentialRecord>,
    profiles: Vec<Document<Profile>>,
    validation_error: Option<String>,
    shadow_warning: Option<String>,
    on_test_ssh: EventHandler<EgressSimulateRequest>,
    on_credential_created: EventHandler<()>,
) -> Element {
    let initial_expanded = rules.peek().get(index).is_some_and(|r| r.is_new_blank);
    let mut expanded = use_signal(move || initial_expanded);
    let mut path_kind = use_signal(|| "prefix".to_owned());
    let mut path_input = use_signal(String::new);
    let mut path_hint = use_signal(String::new);

    let Some(row) = rules.read().get(index).cloned() else {
        return rsx! {};
    };
    let is_git_ssh = row.protocol == ServiceProtocol::GitSsh;
    let is_http = matches!(
        row.protocol,
        ServiceProtocol::Http | ServiceProtocol::Https | ServiceProtocol::Ws | ServiceProtocol::Wss
    );
    let summary_label = if row.label.trim().is_empty() {
        format!("Rule {}", index + 1)
    } else {
        row.label.clone()
    };
    let (action_text, action_cls) = action_badge(&row.action_kind, row.protocol);
    let proto_text = protocol_display(row.protocol);
    let compact_meta = collapsed_summary(&row);

    let mut add_path_pattern = move || {
        let trimmed = path_input().trim().to_owned();
        if trimmed.is_empty() {
            path_hint.set("Enter a path pattern such as /v1/ or /repos/*/pulls.".into());
            return;
        }
        let val = if trimmed.starts_with('/') {
            trimmed
        } else {
            format!("/{trimmed}")
        };
        if val.contains(['?', '#', '\\']) {
            path_hint.set("Path patterns cannot contain ?, #, or backslashes.".into());
            return;
        }
        let pattern = match path_kind().as_str() {
            "glob" => PathPattern::Glob { value: val },
            "exact" => PathPattern::Exact { value: val },
            _ => PathPattern::Prefix { value: val },
        };
        if let Some(item) = rules.write().get_mut(index) {
            item.paths.push(pattern);
        }
        path_input.set(String::new());
        path_hint.set(String::new());
    };

    rsx! {
        div {
            class: if validation_error.is_some() { "egress-rule-card invalid" } else { "egress-rule-card" },
            draggable: allow_reorder,
            ondragstart: move |_| { if allow_reorder { dragged_index.set(Some(index)); } },
            ondragover: move |ev| { if allow_reorder { ev.prevent_default(); } },
            ondrop: move |ev| {
                if allow_reorder {
                    ev.prevent_default();
                    if let Some(from) = dragged_index() {
                        reorder_rules(&mut rules.write(), from, index);
                    }
                    dragged_index.set(None);
                }
            },
            div { class: "egress-rule-head",
                span { class: "egress-rule-order", title: if allow_reorder { "Drag to reorder" } else { "Global evaluation order" }, "#{index + 1}" }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: row.enabled,
                        aria_label: "Enable {summary_label}",
                        onchange: move |ev| {
                            if let Some(item) = rules.write().get_mut(index) { item.enabled = ev.checked(); }
                        },
                    }
                    strong { "{summary_label}" }
                }
                span { class: "egress-verdict {action_cls}", "{action_text}" }
                span { class: "egress-rule-badge", "{proto_text}" }
                if !expanded() {
                    span { class: "egress-rule-summary", "{compact_meta}" }
                }
                div { class: "egress-rule-controls",
                    if allow_reorder {
                        button { r#type: "button", class: "subtle", disabled: index == 0, aria_label: "Move {summary_label} up", onclick: move |_| reorder_rules(&mut rules.write(), index, index.saturating_sub(1)), "Up" }
                        button { r#type: "button", class: "subtle", disabled: index + 1 >= total, aria_label: "Move {summary_label} down", onclick: move |_| reorder_rules(&mut rules.write(), index, index + 1), "Down" }
                    }
                    button { r#type: "button", class: "subtle", aria_expanded: expanded(), aria_label: if expanded() { "Collapse {summary_label}" } else { "Edit {summary_label}" }, onclick: move |_| expanded.toggle(), if expanded() { "Collapse" } else { "Edit" } }
                    button { r#type: "button", class: "subtle", aria_label: "Remove {summary_label}", onclick: move |_| { rules.write().retain(|item| item.id != rule_id); }, "Remove" }
                }
            }
            if let Some(err) = &validation_error { p { class: "egress-inline-error", role: "alert", "{err}" } }
            if let Some(warn) = &shadow_warning { p { class: "egress-inline-warn", role: "status", "{warn}" } }
            if expanded() {
                div { class: "egress-rule-body",
                    div { class: "egress-rule-grid",
                        label { "Label" input { value: row.label.clone(), placeholder: "Anthropic API", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.label = ev.value(); } } } }
                        label { "Action"
                            select {
                                value: row.action_kind.clone(),
                                onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.action_kind = ev.value(); } },
                                option { value: "allow", "Allow" }
                                option { value: "deny", "Deny (always first)" }
                                option { value: "prompt", "Prompt user" }
                                option { value: "inject", "Intercept & Inject" }
                            }
                        }
                        label { "Destination type"
                            select {
                                value: row.dest_kind.clone(),
                                onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.dest_kind = ev.value(); } },
                                option { value: "host", "Exact host" }
                                option { value: "subdomains", "Subdomains" }
                                option { value: "ip", "IP address" }
                                option { value: "cidr", "IP range (CIDR)" }
                            }
                        }
                        label { "Destination" input { value: row.destination.clone(), placeholder: "api.anthropic.com", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.destination = ev.value(); } } } }
                        label { "Protocol"
                            select {
                                value: protocol_name(row.protocol),
                                onchange: move |ev| {
                                    let next_proto = protocol(&ev.value());
                                    if let Some(item) = rules.write().get_mut(index) {
                                        item.protocol = next_proto;
                                        if next_proto == ServiceProtocol::GitSsh && item.ports == "443" {
                                            item.ports = "22".into();
                                            item.placement_kind = "git_ssh_agent".into();
                                        } else if next_proto == ServiceProtocol::Https && item.ports == "22" {
                                            item.ports = "443".into();
                                        }
                                    }
                                },
                                for proto_id in ["https", "http", "wss", "ws", "git_ssh", "socks5", "tcp"] {
                                    option { value: proto_id, selected: protocol_name(row.protocol) == proto_id, "{proto_id}" }
                                }
                            }
                        }
                        label { "Ports" input { value: row.ports.clone(), placeholder: if is_git_ssh { "22" } else { "443" }, oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.ports = ev.value(); } } } }
                    }
                    if is_http {
                        div { class: "egress-subblock",
                            span { class: "egress-subblock-title", "HTTP Methods (empty = all)" }
                            div { class: "egress-method-toggles",
                                for method in ALL_HTTP_METHODS {
                                    {
                                        let is_selected = row.methods.contains(&method);
                                        rsx! {
                                            button {
                                                key: "{method.as_str()}",
                                                r#type: "button",
                                                class: "egress-chip",
                                                aria_pressed: is_selected,
                                                onclick: move |_| {
                                                    if let Some(item) = rules.write().get_mut(index) {
                                                        if let Some(pos) = item.methods.iter().position(|m| *m == method) { item.methods.remove(pos); } else { item.methods.push(method); }
                                                    }
                                                },
                                                "{method.as_str()}"
                                            }
                                        }
                                    }
                                }
                            }
                            span { class: "egress-subblock-title", "Path Patterns" }
                            div { class: "egress-path-chips",
                                for (p_idx, pattern) in row.paths.iter().enumerate() {
                                    span { key: "{p_idx}-{pattern:?}", class: "egress-path-chip",
                                        match pattern {
                                            PathPattern::Prefix { value } => rsx! { code { "prefix: {value}" } },
                                            PathPattern::Glob { value } => rsx! { code { "glob: {value}" } },
                                            PathPattern::Exact { value } => rsx! { code { "exact: {value}" } },
                                        }
                                        button { r#type: "button", class: "chip-remove", aria_label: "Remove path pattern", onclick: move |_| { if let Some(item) = rules.write().get_mut(index) && p_idx < item.paths.len() { item.paths.remove(p_idx); } }, "x" }
                                    }
                                }
                            }
                            div { class: "egress-path-add",
                                select { aria_label: "Path match type", value: path_kind(), onchange: move |ev| path_kind.set(ev.value()), option { value: "prefix", "Prefix" } option { value: "glob", "Glob" } option { value: "exact", "Exact" } }
                                input {
                                    aria_label: "Add path pattern",
                                    placeholder: "/v1/ or /repos/*/pulls",
                                    value: path_input(),
                                    oninput: move |ev| {
                                        path_input.set(ev.value());
                                        if !path_hint().is_empty() {
                                            path_hint.set(String::new());
                                        }
                                    },
                                    onkeydown: move |ev: KeyboardEvent| {
                                        if ev.key() == Key::Enter {
                                            ev.prevent_default();
                                            add_path_pattern();
                                        }
                                    },
                                }
                                button {
                                    r#type: "button",
                                    class: "subtle",
                                    onclick: move |_| add_path_pattern(),
                                    "Add path"
                                }
                            }
                            if !path_hint().is_empty() {
                                p { class: "egress-inline-error", role: "alert", "{path_hint}" }
                            }
                        }
                    }
                    if row.action_kind == "inject" {
                        div { class: "egress-subblock",
                            span { class: "egress-subblock-title", "Credential Injection" }
                            SlotPicker {
                                client: client.clone(),
                                rule_id: row.id.clone(),
                                slot: row.credential_slot.clone(),
                                is_git_ssh,
                                placeholder_format: row.placeholder_format,
                                credentials: credentials.clone(),
                                profiles: profiles.clone(),
                                on_select: move |next_slot: String| { if let Some(item) = rules.write().get_mut(index) { item.credential_slot = next_slot; } },
                                on_created: move |created_slot: String| { if let Some(item) = rules.write().get_mut(index) { item.credential_slot = created_slot; } on_credential_created.call(()); },
                            }
                            if !is_git_ssh {
                                div { class: "egress-rule-grid",
                                    label { "Placement"
                                        select {
                                            value: row.placement_kind.clone(),
                                            onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.placement_kind = ev.value(); } },
                                            option { value: "bearer", "Authorization: Bearer" }
                                            option { value: "header", "Custom HTTP header" }
                                            option { value: "basic", "HTTP Basic" }
                                            option { value: "query_param", "Query parameter" }
                                            option { value: "placeholder_swap", "Placeholder swap" }
                                            option { value: "hmac_sha256", "HMAC-SHA256 header" }
                                            option { value: "aws_sigv4", "AWS SigV4" }
                                        }
                                    }
                                    if matches!(row.placement_kind.as_str(), "header" | "placeholder_swap" | "hmac_sha256") {
                                        label { "Header name" input { value: row.header_name.clone(), placeholder: "x-api-key", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.header_name = ev.value(); } } } }
                                    }
                                    if row.placement_kind == "header" {
                                        label { "Header prefix" input { value: row.header_prefix.clone(), placeholder: "token ", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.header_prefix = ev.value(); } } } }
                                    }
                                    if row.placement_kind == "basic" {
                                        label { "Basic username (optional)" input { value: row.basic_username.clone(), placeholder: "x-access-token", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.basic_username = ev.value(); } } } }
                                    }
                                    if row.placement_kind == "query_param" {
                                        label { "Query parameter name" input { value: row.query_param.clone(), placeholder: "api_key", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.query_param = ev.value(); } } } }
                                    }
                                    if row.placement_kind == "hmac_sha256" {
                                        label { "Timestamp header (optional)" input { value: row.hmac_timestamp_header.clone(), placeholder: "x-timestamp", oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.hmac_timestamp_header = ev.value(); } } } }
                                    }
                                    if row.placement_kind == "aws_sigv4" {
                                        label { "AWS Service" input { value: row.aws_service.clone(), oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.aws_service = ev.value(); } } } }
                                        label { "AWS Region" input { value: row.aws_region.clone(), oninput: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.aws_region = ev.value(); } } } }
                                    }
                                    label { "Placeholder format"
                                        select {
                                            value: format!("{:?}", row.placeholder_format),
                                            onchange: move |ev| {
                                                let parsed = match ev.value().as_str() {
                                                    "AnthropicApiKey" => PlaceholderFormat::AnthropicApiKey,
                                                    "OpenAiApiKey" => PlaceholderFormat::OpenAiApiKey,
                                                    "BearerToken" => PlaceholderFormat::BearerToken,
                                                    "AwsAccessKey" => PlaceholderFormat::AwsAccessKey,
                                                    _ => PlaceholderFormat::Opaque,
                                                };
                                                if let Some(item) = rules.write().get_mut(index) { item.placeholder_format = parsed; }
                                            },
                                            for fmt in ALL_PLACEHOLDER_FORMATS { option { value: format!("{fmt:?}"), selected: row.placeholder_format == fmt, "{placeholder_format_label(fmt)}" } }
                                        }
                                    }
                                }
                                if row.placement_kind == "placeholder_swap" {
                                    div { class: "egress-toggles-bar",
                                        label { class: "check",
                                            input { r#type: "checkbox", checked: row.placeholder_in_query, onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.placeholder_in_query = ev.checked(); } } }
                                            "Swap in query string"
                                        }
                                        label { class: "check",
                                            input { r#type: "checkbox", checked: row.placeholder_in_body, onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.placeholder_in_body = ev.checked(); } } }
                                            "Swap in request body"
                                        }
                                    }
                                }
                                label { class: "check",
                                    input { r#type: "checkbox", checked: row.scrub_response, onchange: move |ev| { if let Some(item) = rules.write().get_mut(index) { item.scrub_response = ev.checked(); } } }
                                    "Scrub leaked secret values from upstream responses (forces Accept-Encoding: identity)"
                                }
                            }
                        }
                    }
                    if is_git_ssh {
                        GitSshRuleFields { client: client.clone(), index, row: row.clone(), rules, on_test_ssh }
                    }
                }
            }
        }
    }
}
