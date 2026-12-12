//! Upstream proxy and custom CA trust section for `PolicyForm`.

use dioxus::prelude::*;
use gatehouse_wire::{DestinationPattern, EnsureValid, UpstreamProxyConfig, UpstreamProxyKind};

/// Formats `bypass_hosts` into a comma-separated input value, preserving hosts, subdomains, IPs, and CIDRs.
pub(super) fn format_bypass_hosts(proxy: Option<&UpstreamProxyConfig>) -> String {
    proxy
        .map(|p| {
            p.bypass_hosts
                .iter()
                .map(|d| match d {
                    DestinationPattern::Host { name } => name.clone(),
                    DestinationPattern::Subdomains { suffix } => format!("*.{suffix}"),
                    DestinationPattern::Ip { address } => address.to_string(),
                    DestinationPattern::Cidr { address, prefix } => format!("{address}/{prefix}"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Validates and parses the upstream proxy form fields into an `UpstreamProxyConfig`.
pub(super) fn parse_upstream_proxy(
    kind: UpstreamProxyKind,
    host: &str,
    port: &str,
    slot: &str,
    bypass: &str,
) -> Result<UpstreamProxyConfig, String> {
    let port = port
        .trim()
        .parse::<u16>()
        .map_err(|_| "Enter a valid upstream proxy port.".to_owned())?;
    let mut bypass_hosts = Vec::new();
    for entry in bypass.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let lower = entry.to_ascii_lowercase();
        let parsed = if let Some(suffix) = lower.strip_prefix("*.") {
            DestinationPattern::Subdomains {
                suffix: suffix.to_owned(),
            }
        } else if let Some((addr_str, prefix_str)) = lower.split_once('/') {
            let address = addr_str
                .parse()
                .map_err(|_| format!("Invalid bypass CIDR IP: {entry}"))?;
            let prefix = prefix_str
                .parse()
                .map_err(|_| format!("Invalid bypass CIDR prefix: {entry}"))?;
            DestinationPattern::Cidr { address, prefix }
        } else if let Ok(address) = lower.parse() {
            DestinationPattern::Ip { address }
        } else {
            DestinationPattern::Host { name: lower }
        };
        bypass_hosts.push(parsed);
    }
    let cfg = UpstreamProxyConfig {
        kind,
        host: host.trim().to_ascii_lowercase(),
        port,
        credential_slot: (!slot.trim().is_empty()).then(|| slot.trim().to_owned()),
        bypass_hosts,
    };
    cfg.ensure_valid().map_err(|err| err.to_string())?;
    Ok(cfg)
}

/// Collapsible upstream proxy and custom CA trust controls.
#[component]
pub(super) fn UpstreamProxySection(
    mut proxy_enabled: Signal<bool>,
    mut proxy_kind: Signal<UpstreamProxyKind>,
    mut proxy_host: Signal<String>,
    mut proxy_port: Signal<String>,
    mut proxy_slot: Signal<String>,
    mut proxy_bypass: Signal<String>,
    mut ca_pems_text: Signal<String>,
    ca_fps: Vec<String>,
) -> Element {
    rsx! {
        details { class: "workspace-section full",
            summary { "Upstream proxy & custom CA trust" }
            label { class: "check",
                input { r#type: "checkbox", checked: proxy_enabled(), onchange: move |ev| proxy_enabled.set(ev.checked()) }
                "Chain outbound connections through an upstream proxy (fail-closed, never falls back to direct)"
            }
            if proxy_enabled() {
                div { class: "egress-rule-grid",
                    label { "Proxy type"
                        select {
                            value: match proxy_kind() {
                                UpstreamProxyKind::Http => "http",
                                UpstreamProxyKind::Https => "https",
                                UpstreamProxyKind::Socks5 => "socks5",
                            },
                            onchange: move |ev| proxy_kind.set(match ev.value().as_str() {
                                "https" => UpstreamProxyKind::Https,
                                "socks5" => UpstreamProxyKind::Socks5,
                                _ => UpstreamProxyKind::Http,
                            }),
                            option { value: "http", "HTTP" }
                            option { value: "https", "HTTPS" }
                            option { value: "socks5", "SOCKS5" }
                        }
                    }
                    label { "Proxy host" input { value: proxy_host(), placeholder: "proxy.internal", oninput: move |ev| proxy_host.set(ev.value()) } }
                    label { "Proxy port" input { r#type: "number", min: 1, max: 65535, value: proxy_port(), oninput: move |ev| proxy_port.set(ev.value()) } }
                    label { "Credential slot (optional)" input { value: proxy_slot(), placeholder: "corp_proxy", oninput: move |ev| proxy_slot.set(ev.value()) } }
                    label { "Bypass hosts (comma-separated)" input { value: proxy_bypass(), placeholder: "internal.local, *.corp.local", oninput: move |ev| proxy_bypass.set(ev.value()) } }
                }
            }
            label { "Policy upstream CA PEM bundle (optional)"
                textarea { rows: 4, spellcheck: false, placeholder: "-----BEGIN CERTIFICATE-----", value: ca_pems_text(), oninput: move |ev| ca_pems_text.set(ev.value()) }
            }
            if !ca_fps.is_empty() {
                ul { class: "fingerprint-list",
                    for fp in ca_fps { li { code { "SHA-256: {fp}" } } }
                }
            }
        }
    }
}
