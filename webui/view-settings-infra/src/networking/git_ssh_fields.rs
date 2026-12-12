//! Unified Git SSH Remote Rule editor with live SHA-256 `known_hosts` preview, TOFU probe, and simulator trigger.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    EgressSimulateRequest, ServiceProtocol, SshHostKeyProbeRequest, SshHostKeyProbeResult,
    SshKeyPurpose,
};

use super::crypto::known_hosts_fingerprints;
use super::rule_draft::EgressRuleDraft;

#[component]
pub(super) fn GitSshRuleFields(
    client: Client,
    index: usize,
    row: EgressRuleDraft,
    mut rules: Signal<Vec<EgressRuleDraft>>,
    on_test_ssh: EventHandler<EgressSimulateRequest>,
) -> Element {
    let mut probing = use_signal(|| false);
    let mut probe_result = use_signal(|| None::<SshHostKeyProbeResult>);
    let mut probe_error = use_signal(String::new);
    let mut inline_test = use_signal(|| None::<(String, &'static str)>);

    let fingerprints = if row.git_known_hosts.trim().is_empty() {
        Vec::new()
    } else {
        known_hosts_fingerprints(&row.git_known_hosts)
    };
    let host_for_probe = row.destination.trim().to_ascii_lowercase();
    let port_for_probe = row
        .ports
        .split(',')
        .next()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(22);

    rsx! {
        div { class: "egress-subblock",
            span { class: "egress-subblock-title", "Filtered Git SSH Proxy" }
            p { class: "field-help",
                "Private SSH keys never enter sandboxes or JIT workers. Hard per-repository or read-only enforcement requires L7 Git HTTPS rules or forge-scoped deploy keys."
            }
            div { class: "egress-rule-grid",
                label { "Allowed SSH users"
                    input {
                        value: row.git_allowed_users.clone(),
                        placeholder: "git",
                        oninput: move |ev| {
                            if let Some(item) = rules.write().get_mut(index) {
                                item.git_allowed_users = ev.value();
                            }
                        },
                    }
                }
                label { "Key purpose"
                    select {
                        value: if row.git_key_purpose == SshKeyPurpose::GitSigning { "git_signing" } else { "ssh_auth" },
                        onchange: move |ev| {
                            let purpose = if ev.value() == "git_signing" {
                                SshKeyPurpose::GitSigning
                            } else {
                                SshKeyPurpose::SshAuth
                            };
                            if let Some(item) = rules.write().get_mut(index) {
                                item.git_key_purpose = purpose;
                            }
                        },
                        option { value: "ssh_auth", "SSH Auth" }
                        option { value: "git_signing", "Git Commit Signing (SSHSIG)" }
                    }
                }
                label { "URL aliases (comma-separated)"
                    input {
                        value: row.git_url_aliases.clone(),
                        placeholder: "git@github.com:, ssh://git@github.com/",
                        oninput: move |ev| {
                            if let Some(item) = rules.write().get_mut(index) {
                                item.git_url_aliases = ev.value();
                            }
                        },
                    }
                }
            }
            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: row.git_allow_unbound_host_key,
                    onchange: move |ev| {
                        if let Some(item) = rules.write().get_mut(index) {
                            item.git_allow_unbound_host_key = ev.checked();
                        }
                    },
                }
                "Allow unbound host key auth (enable for Forgejo or servers without publickey-hostbound-v00@openssh.com)"
            }
            div { class: "egress-known-hosts-head",
                span { class: "egress-subblock-title", "Pinned known_hosts" }
                button {
                    r#type: "button",
                    class: "subtle",
                    disabled: probing() || host_for_probe.is_empty(),
                    onclick: {
                        let api = client.clone();
                        let target_host = host_for_probe.clone();
                        move |_| {
                            if probing() {
                                return;
                            }
                            let req = SshHostKeyProbeRequest {
                                host: target_host.clone(),
                                port: port_for_probe,
                            };
                            probing.set(true);
                            probe_error.set(String::new());
                            probe_result.set(None);
                            let api = api.clone();
                            spawn(async move {
                                match api.probe_ssh_host_key(&req).await {
                                    Ok(res) => probe_result.set(Some(res)),
                                    Err(err) => probe_error.set(err.to_string()),
                                }
                                probing.set(false);
                            });
                        }
                    },
                    if probing() { "Probing host key…" } else { "Probe host key (TOFU)" }
                }
            }
            if !probe_error().is_empty() {
                p { class: "egress-inline-error", role: "alert", "{probe_error}" }
            }
            if let Some(probed) = probe_result() {
                div { class: "egress-tofu-preview", role: "status",
                    code { "{probed.key_type} -> {probed.fingerprint_sha256}" }
                    div { class: "egress-rule-controls",
                        button {
                            r#type: "button",
                            class: "primary",
                            onclick: {
                                let line = probed.known_hosts_line.clone();
                                move |_| {
                                    if let Some(item) = rules.write().get_mut(index) {
                                        let trimmed = item.git_known_hosts.trim();
                                        if !trimmed.lines().any(|existing| existing.trim() == line) {
                                            item.git_known_hosts = if trimmed.is_empty() {
                                                line.clone()
                                            } else {
                                                format!("{trimmed}\n{line}")
                                            };
                                        }
                                    }
                                    probe_result.set(None);
                                }
                            },
                            "Pin to known_hosts"
                        }
                        button {
                            r#type: "button",
                            class: "subtle",
                            onclick: move |_| probe_result.set(None),
                            "Dismiss"
                        }
                    }
                }
            }
            label { aria_label: "Pinned known_hosts",
                textarea {
                    rows: 3,
                    spellcheck: false,
                    placeholder: "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI...",
                    value: row.git_known_hosts.clone(),
                    oninput: move |ev| {
                        if let Some(item) = rules.write().get_mut(index) {
                            item.git_known_hosts = ev.value();
                        }
                    },
                }
            }
            if !fingerprints.is_empty() {
                ul { class: "fingerprint-list",
                    for fp in fingerprints {
                        li {
                            if let Some(err) = fp.error {
                                span { class: "egress-inline-error", "{fp.hosts}: {err}" }
                            } else {
                                code {
                                    if fp.is_cert_authority { "@cert-authority " }
                                    "{fp.hosts} ({fp.key_type}) -> {fp.fingerprint}"
                                }
                            }
                        }
                    }
                }
            }
            div { class: "egress-rule-controls",
                button {
                    r#type: "button",
                    class: "subtle",
                    onclick: move |_| {
                        let host = row.destination.trim().to_ascii_lowercase();
                        let port = row
                            .ports
                            .split(',')
                            .next()
                            .and_then(|s| s.trim().parse::<u16>().ok())
                            .unwrap_or(22);
                        let user = row
                            .git_allowed_users
                            .split(',')
                            .map(str::trim)
                            .find(|s| !s.is_empty())
                            .unwrap_or("git")
                            .to_owned();
                        let verdict = match row.to_rule() {
                            Ok(_) if row.enabled => {
                                (format!("Valid · git@{host}:{port} -> slot:{}", row.credential_slot.trim()), "verdict-git-ssh")
                            }
                            Ok(_) => ("Rule disabled".into(), "verdict-prompted"),
                            Err(err) => (err, "verdict-denied"),
                        };
                        inline_test.set(Some(verdict));
                        on_test_ssh.call(EgressSimulateRequest {
                            host,
                            port,
                            protocol: ServiceProtocol::GitSsh,
                            method: None,
                            path: None,
                            ssh_user: Some(user),
                            ssh_key_purpose: Some(row.git_key_purpose),
                            resolved_ips: Vec::new(),
                        });
                    },
                    "Test SSH Rule"
                }
                if let Some((text, cls)) = inline_test() {
                    span { class: "egress-verdict {cls}", role: "status", "{text}" }
                }
            }
        }
    }
}
