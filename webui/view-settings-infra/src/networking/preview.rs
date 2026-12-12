//! Embedded dry-run policy simulator with quick-paste parsing and instant verdict inspection.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
#[cfg(test)]
use gatehouse_webui_api::{NetworkPreviewDecision, NetworkPreviewResult};
use gatehouse_wire::{
    EgressSimulateRequest, EgressSimulateResult, EgressTrafficDecision, HttpMethod,
    NetworkPolicyDefinition, ServiceProtocol, SshKeyPurpose,
};

use super::model::{protocol, protocol_name};
use super::probe::parse_quick_probe;
use super::rule_draft::ALL_HTTP_METHODS;
use super::simulator::{detect_shadowed_rules, effective_placement_label, simulate_policy_locally};

#[cfg(test)]
pub(super) fn format_preview_result(preview: &NetworkPreviewResult) -> String {
    let prefix = match preview.effective_decision() {
        NetworkPreviewDecision::Allow => "Allowed",
        NetworkPreviewDecision::Prompt => "Prompt user",
        NetworkPreviewDecision::Deny => "Blocked",
    };
    format!("{prefix}: {}", preview.reason)
}

fn verdict_badge(decision: EgressTrafficDecision) -> (&'static str, &'static str) {
    match decision {
        EgressTrafficDecision::Allowed => ("Allowed", "verdict-allowed"),
        EgressTrafficDecision::Denied => ("Denied", "verdict-denied"),
        EgressTrafficDecision::Prompted => ("Prompted", "verdict-prompted"),
        EgressTrafficDecision::Injected => ("Injected", "verdict-injected"),
        EgressTrafficDecision::Scrubbed => ("Scrubbed", "verdict-scrubbed"),
        EgressTrafficDecision::PlaceholderLeakBlocked => ("Leak Blocked", "verdict-leak-blocked"),
        EgressTrafficDecision::GitSshSigned => ("Git SSH Allowed", "verdict-git-ssh"),
        EgressTrafficDecision::GitSshDenied => ("Git SSH Denied", "verdict-denied"),
    }
}

/// Embedded L7/Git-SSH dry-run policy simulator used in both `PolicyForm` and `PolicyDetail`.
#[component]
pub fn PolicySimulator(
    client: Client,
    policy: NetworkPolicyDefinition,
    #[props(default)] is_saved: bool,
    #[props(default = 0)] skipped_invalid_rules: usize,
    #[props(default)] probe_trigger: Option<Signal<Option<EgressSimulateRequest>>>,
) -> Element {
    let mut live_policy = use_signal(|| policy.clone());
    if *live_policy.peek() != policy {
        live_policy.set(policy.clone());
    }
    let mut quick_input = use_signal(String::new);
    let mut host = use_signal(|| "api.github.com".to_owned());
    let mut port = use_signal(|| "443".to_owned());
    let mut proto = use_signal(|| ServiceProtocol::Https);
    let mut method = use_signal(|| "GET".to_owned());
    let mut path = use_signal(|| "/repos/org/repo/pulls".to_owned());
    let mut ssh_user = use_signal(|| "git".to_owned());
    let mut ssh_purpose = use_signal(|| SshKeyPurpose::SshAuth);
    let mut addresses = use_signal(String::new);
    let mut parse_error = use_signal(String::new);
    let mut sim_result = use_signal(|| None::<EgressSimulateResult>);
    let mut sim_seq = use_signal(|| 0_u64);
    let mut busy = use_signal(|| false);

    use_effect(move || {
        if let Some(mut trigger) = probe_trigger {
            let pending = trigger.read().clone();
            if let Some(req) = pending {
                host.set(req.host.clone());
                port.set(req.port.to_string());
                proto.set(req.protocol);
                if let Some(m) = req.method {
                    method.set(m.as_str().to_owned());
                }
                path.set(req.path.clone().unwrap_or_default());
                if let Some(u) = &req.ssh_user {
                    ssh_user.set(u.clone());
                }
                if let Some(purpose) = req.ssh_key_purpose {
                    ssh_purpose.set(purpose);
                }
                sim_result.set(Some(simulate_policy_locally(&live_policy.read(), &req)));
                parse_error.set(String::new());
                trigger.set(None);
                document::eval(
                    "document.getElementById('egress-policy-simulator')?.scrollIntoView({behavior:'smooth',block:'nearest'});",
                );
            }
        }
    });

    let shadow_warnings = detect_shadowed_rules(&policy.rules);
    let rule_labels: std::collections::BTreeMap<String, String> = policy
        .rules
        .iter()
        .map(|r| {
            let label = if r.label.trim().is_empty() {
                r.id.clone()
            } else {
                r.label.clone()
            };
            (r.id.clone(), label)
        })
        .collect();
    let is_git_ssh = proto() == ServiceProtocol::GitSsh;

    let evaluate_request = {
        let client = client.clone();
        move |req: EgressSimulateRequest| {
            let current_policy = live_policy.read().clone();
            parse_error.set(String::new());
            let seq = sim_seq().wrapping_add(1);
            sim_seq.set(seq);
            let local = simulate_policy_locally(&current_policy, &req);
            sim_result.set(Some(local));
            if is_saved {
                let api = client.clone();
                let payload = gatehouse_wire::SimulatePolicyRequest {
                    policy_id: Some(current_policy.id),
                    expected_revision: None,
                    draft: None,
                    request: req,
                };
                busy.set(true);
                spawn(async move {
                    if let Ok(remote) = api.simulate_network_policy(&payload).await
                        && sim_seq() == seq
                    {
                        sim_result.set(Some(remote));
                    }
                    if sim_seq() == seq {
                        busy.set(false);
                    }
                });
            }
        }
    };

    let run_from_fields = {
        let mut eval = evaluate_request.clone();
        move || {
            let parsed_port = match port().trim().parse::<u16>() {
                Ok(p) if p > 0 => p,
                _ => {
                    parse_error.set("Enter a valid port between 1 and 65535.".into());
                    return;
                }
            };
            let trimmed_host = host().trim().to_ascii_lowercase();
            if trimmed_host.is_empty() {
                parse_error.set("Enter a target host or IP.".into());
                return;
            }
            let Ok(resolved_ips) = addresses()
                .split(',')
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().parse())
                .collect::<Result<Vec<_>, _>>()
            else {
                parse_error.set("Enter comma-separated IPv4 or IPv6 addresses.".into());
                return;
            };
            let current_proto = proto();
            let current_ssh = current_proto == ServiceProtocol::GitSsh;
            let req = EgressSimulateRequest {
                host: trimmed_host,
                port: parsed_port,
                protocol: current_proto,
                method: (!current_ssh)
                    .then(|| method().parse::<HttpMethod>().ok())
                    .flatten(),
                path: (!current_ssh && !path().trim().is_empty()).then(|| path().trim().to_owned()),
                ssh_user: (current_ssh && !ssh_user().trim().is_empty())
                    .then(|| ssh_user().trim().to_owned()),
                ssh_key_purpose: current_ssh.then_some(ssh_purpose()),
                resolved_ips,
            };
            eval(req);
        }
    };

    let run_quick_paste = {
        let mut eval = evaluate_request;
        move || match parse_quick_probe(&quick_input()) {
            Ok(parsed) => {
                let is_ssh = parsed.protocol == ServiceProtocol::GitSsh;
                host.set(parsed.host.clone());
                port.set(parsed.port.to_string());
                proto.set(parsed.protocol);
                if let Some(m) = parsed.method {
                    method.set(m.as_str().to_owned());
                }
                path.set(parsed.path.clone().unwrap_or_default());
                if let Some(u) = &parsed.ssh_user {
                    ssh_user.set(u.clone());
                }
                let resolved_ips = addresses()
                    .split(',')
                    .filter(|v| !v.trim().is_empty())
                    .filter_map(|v| v.trim().parse().ok())
                    .collect();
                eval(EgressSimulateRequest {
                    host: parsed.host,
                    port: parsed.port,
                    protocol: parsed.protocol,
                    method: (!is_ssh).then_some(parsed.method).flatten(),
                    path: (!is_ssh).then_some(parsed.path).flatten(),
                    ssh_user: is_ssh.then_some(parsed.ssh_user).flatten(),
                    ssh_key_purpose: is_ssh.then_some(ssh_purpose()),
                    resolved_ips,
                });
            }
            Err(err) => parse_error.set(err),
        }
    };

    rsx! {
        section { id: "egress-policy-simulator", class: "egress-simulator", aria_label: "Dry-run policy simulator",
            h3 { "Dry-Run Policy Simulator" }
            p { class: "field-help",
                if is_saved {
                    "Paste a request (for example POST https://api.github.com/repos/org/repo/pulls or git@github.com:org/repo) or edit fields below. Evaluates via the server simulator without opening upstream connections."
                } else {
                    "Paste a request (for example POST https://api.github.com/repos/org/repo/pulls or git@github.com:org/repo) or edit fields below. Runs locally with zero network calls."
                }
            }
            if skipped_invalid_rules > 0 {
                p { class: "egress-inline-warn", role: "status",
                    "{skipped_invalid_rules} draft rule(s) have validation errors and are excluded from this simulation."
                }
            }
            div { class: "egress-quick-paste",
                input {
                    aria_label: "Quick-paste request or Git SSH remote",
                    placeholder: "POST https://api.github.com/repos/org/repo/pulls or git@github.com:org/repo",
                    value: quick_input(),
                    oninput: move |ev| quick_input.set(ev.value()),
                    onkeydown: {
                        let mut run = run_quick_paste.clone();
                        move |ev: KeyboardEvent| {
                            if ev.key() == Key::Enter {
                                ev.prevent_default();
                                run();
                            }
                        }
                    },
                }
                button {
                    r#type: "button",
                    class: "subtle",
                    onclick: {
                        let mut run = run_quick_paste;
                        move |_| run()
                    },
                    "Parse & simulate"
                }
            }
            div { class: "egress-rule-grid",
                label { "Host"
                    input { aria_label: "Policy test host", value: host(), oninput: move |ev| host.set(ev.value()) }
                }
                label { "Port"
                    input { aria_label: "Policy test port", r#type: "number", min: 1, max: 65535, value: port(), oninput: move |ev| port.set(ev.value()) }
                }
                label { "Protocol"
                    select {
                        aria_label: "Policy test protocol",
                        value: protocol_name(proto()),
                        onchange: move |ev| proto.set(protocol(&ev.value())),
                        for id in ["https", "http", "wss", "ws", "git_ssh", "socks5", "tcp"] {
                            option { value: id, selected: protocol_name(proto()) == id, "{id}" }
                        }
                    }
                }
                if is_git_ssh {
                    label { "SSH user"
                        input { value: ssh_user(), oninput: move |ev| ssh_user.set(ev.value()) }
                    }
                    label { "SSH key purpose"
                        select {
                            value: if ssh_purpose() == SshKeyPurpose::GitSigning { "git_signing" } else { "ssh_auth" },
                            onchange: move |ev| {
                                ssh_purpose.set(if ev.value() == "git_signing" { SshKeyPurpose::GitSigning } else { SshKeyPurpose::SshAuth });
                            },
                            option { value: "ssh_auth", "SSH Auth" }
                            option { value: "git_signing", "Git Signing" }
                        }
                    }
                } else {
                    label { "Method"
                        select {
                            value: method(),
                            onchange: move |ev| method.set(ev.value()),
                            for m in ALL_HTTP_METHODS {
                                option { value: m.as_str(), selected: method() == m.as_str(), "{m.as_str()}" }
                            }
                        }
                    }
                    label { "Path"
                        input { value: path(), placeholder: "/v1/messages", oninput: move |ev| path.set(ev.value()) }
                    }
                }
                label { "Resolved IPs (optional)"
                    input { aria_label: "Policy test addresses", value: addresses(), placeholder: "203.0.113.10", oninput: move |ev| addresses.set(ev.value()) }
                }
            }
            div { class: "egress-rule-controls",
                button {
                    r#type: "button",
                    class: "primary",
                    disabled: busy(),
                    onclick: {
                        let mut run = run_from_fields;
                        move |_| run()
                    },
                    if busy() { "Simulating…" } else { "Simulate" }
                }
            }
            if !parse_error().is_empty() {
                p { class: "egress-inline-error", role: "alert", "{parse_error}" }
            }
            if let Some(res) = sim_result() {
                div { class: "egress-sim-result", role: "status",
                    {
                        let (label, cls) = verdict_badge(res.decision);
                        let rule_origin = res.matched_rule_label.clone().or(res.matched_rule_id.clone()).unwrap_or_else(|| "Policy default mode".into());
                        let slots = if res.injected_slots.is_empty() { "None".into() } else { res.injected_slots.join(", ") };
                        rsx! {
                            div { class: "egress-sim-head",
                                span { class: "egress-verdict {cls}", "{label}" }
                                span { "{res.reason}" }
                            }
                            if !res.near_misses.is_empty() {
                                ul { class: "egress-near-misses",
                                    for miss in res.near_misses.iter() {
                                        li { "{miss}" }
                                    }
                                }
                            }
                            dl { class: "egress-detail-dl",
                                dt { "Winning rule" } dd { "{rule_origin}" }
                                if let Some(cp) = &res.canonical_path {
                                    dt { "Canonical path" } dd { "{cp}" }
                                }
                                dt { "Injected slots" } dd { "{slots}" }
                                dt { "TLS inspection" } dd { if res.requires_tls_interception { "Required (MITM)" } else { "Passthrough" } }
                                dt { "Placement" } dd { {effective_placement_label(policy.placement)} }
                            }
                        }
                    }
                }
            }
            if !shadow_warnings.is_empty() {
                div { class: "egress-inline-warn",
                    strong { "Shadowed rule warnings ({shadow_warnings.len()})" }
                    ul {
                        for (rule_id, msg) in shadow_warnings {
                            {
                                let name = rule_labels.get(&rule_id).map_or(rule_id.as_str(), String::as_str);
                                rsx! { li { key: "{rule_id}", "{name}: {msg}" } }
                            }
                        }
                    }
                }
            }
        }
    }
}
