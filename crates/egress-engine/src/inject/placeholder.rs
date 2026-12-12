use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    CredentialDeliveryMode, InjectionPlacement, InjectionSpec, ResolvedEgressBinding,
};
use http::HeaderMap;
use zeroize::Zeroizing;

/// Active per-session placeholders (`slot -> Vec<Zeroizing<String>>`) monitored for exfiltration.
#[derive(Clone, Default)]
pub struct ActivePlaceholders {
    by_slot: BTreeMap<String, Vec<Zeroizing<String>>>,
}

impl ActivePlaceholders {
    /// Collects placeholders strictly from `EgressInjected` bindings (including `extra_env`).
    pub fn from_bindings(bindings: &[ResolvedEgressBinding]) -> Self {
        let mut by_slot: BTreeMap<String, Vec<Zeroizing<String>>> = BTreeMap::new();
        for binding in bindings {
            if !matches!(
                binding.delivery,
                CredentialDeliveryMode::EgressInjected { .. }
            ) {
                continue;
            }
            let entry = by_slot.entry(binding.credential_slot.clone()).or_default();
            if let Some(ph) = &binding.placeholder
                && !ph.is_empty()
            {
                entry.push(Zeroizing::new(ph.clone()));
            }
            for (_, val) in &binding.extra_env {
                if !val.is_empty() && !entry.iter().any(|e| e.as_str() == val.as_str()) {
                    entry.push(Zeroizing::new(val.clone()));
                }
            }
            if entry.is_empty() {
                by_slot.remove(&binding.credential_slot);
            }
        }
        Self { by_slot }
    }

    pub fn is_empty(&self) -> bool {
        self.by_slot.is_empty()
    }

    pub fn get(&self, slot: &str) -> Option<&str> {
        self.by_slot
            .get(slot)
            .and_then(|vals| vals.first())
            .map(|z| z.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.by_slot
            .iter()
            .flat_map(|(k, vals)| vals.iter().map(move |v| (k.as_str(), v.as_str())))
    }

    /// Computes which placeholders are allowed in headers, query params, or body for this request.
    pub fn disallowed_for(
        &self,
        winning_injections: Option<&[InjectionSpec]>,
    ) -> AllowedPlaceholderLocations {
        let mut allowed_headers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut allowed_query_any = BTreeSet::new();
        let mut allowed_query_params: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut allowed_body = BTreeSet::new();
        if let Some(specs) = winning_injections {
            for spec in specs {
                if !self.by_slot.contains_key(&spec.credential_slot) {
                    continue;
                }
                match &spec.placement {
                    InjectionPlacement::Header { name, .. } => {
                        allowed_headers
                            .entry(name.to_ascii_lowercase())
                            .or_default()
                            .insert(spec.credential_slot.clone());
                    }
                    InjectionPlacement::Bearer
                    | InjectionPlacement::Basic { .. }
                    | InjectionPlacement::AwsSigV4 { .. } => {
                        allowed_headers
                            .entry("authorization".into())
                            .or_default()
                            .insert(spec.credential_slot.clone());
                    }
                    InjectionPlacement::QueryParam { name } => {
                        allowed_query_params
                            .entry(name.clone())
                            .or_default()
                            .insert(spec.credential_slot.clone());
                    }
                    InjectionPlacement::PlaceholderSwap {
                        header,
                        in_query,
                        in_body,
                    } => {
                        if let Some(h) = header {
                            allowed_headers
                                .entry(h.to_ascii_lowercase())
                                .or_default()
                                .insert(spec.credential_slot.clone());
                        } else if !*in_query && !*in_body {
                            allowed_headers
                                .entry("authorization".into())
                                .or_default()
                                .insert(spec.credential_slot.clone());
                        }
                        if *in_query {
                            allowed_query_any.insert(spec.credential_slot.clone());
                        }
                        if *in_body {
                            allowed_body.insert(spec.credential_slot.clone());
                        }
                    }
                    InjectionPlacement::HmacSha256 { header, .. } => {
                        allowed_headers
                            .entry(header.to_ascii_lowercase())
                            .or_default()
                            .insert(spec.credential_slot.clone());
                    }
                    InjectionPlacement::GitSshAgent => {}
                }
            }
        }
        AllowedPlaceholderLocations {
            headers: allowed_headers,
            query_any: allowed_query_any,
            query_params: allowed_query_params,
            body: allowed_body,
        }
    }

    /// Scans raw header bytes, path, and query parameters for leaked placeholders.
    pub fn ensure_no_head_leak(
        &self,
        headers: &HeaderMap,
        raw_path_and_query: &str,
        allowed: &AllowedPlaceholderLocations,
    ) -> Result<(), String> {
        if self.by_slot.is_empty() {
            return Ok(());
        }
        let decoded_pq = percent_decode_lossy(raw_path_and_query);
        let (raw_path, raw_query) = raw_path_and_query
            .split_once('?')
            .unwrap_or((raw_path_and_query, ""));
        let (dec_path, dec_query) = decoded_pq.split_once('?').unwrap_or((&decoded_pq, ""));

        for (slot, ph) in self.iter() {
            let needle_bytes = ph.as_bytes();
            if raw_path.contains(ph) || dec_path.contains(ph) {
                return Err(slot.to_owned());
            }
            if is_query_leaking(raw_query, slot, ph, allowed)
                || is_query_leaking(dec_query, slot, ph, allowed)
            {
                return Err(slot.to_owned());
            }
            for (name, val) in headers {
                // Always scan raw bytes so non-UTF8 obs-text bytes cannot bypass scanning.
                if contains_subslice(val.as_bytes(), needle_bytes) {
                    let lname = name.as_str().to_ascii_lowercase();
                    let permitted = allowed
                        .headers
                        .get(&lname)
                        .is_some_and(|slots| slots.contains(slot));
                    if !permitted {
                        return Err(slot.to_owned());
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns placeholder byte needles that must NOT appear in the outbound request body.
    pub fn forbidden_body_needles(
        &self,
        allowed: &AllowedPlaceholderLocations,
    ) -> Vec<(String, Zeroizing<Vec<u8>>)> {
        self.iter()
            .filter(|(slot, _)| !allowed.body.contains(*slot))
            .map(|(slot, ph)| (slot.to_owned(), Zeroizing::new(ph.as_bytes().to_vec())))
            .collect()
    }
}

/// Permitted placeholder locations for a matched `InterceptAndInject` rule.
#[derive(Debug, Default)]
pub struct AllowedPlaceholderLocations {
    pub headers: BTreeMap<String, BTreeSet<String>>,
    pub query_any: BTreeSet<String>,
    pub query_params: BTreeMap<String, BTreeSet<String>>,
    pub body: BTreeSet<String>,
}

fn is_query_leaking(
    query: &str,
    slot: &str,
    needle: &str,
    allowed: &AllowedPlaceholderLocations,
) -> bool {
    if query.is_empty() || !query.contains(needle) {
        return false;
    }
    if allowed.query_any.contains(slot) {
        return false;
    }
    for part in query.split('&') {
        if !part.contains(needle) {
            continue;
        }
        let Some((key, val)) = part.split_once('=') else {
            return true;
        };
        if key.contains(needle) {
            return true;
        }
        let param_allowed = allowed
            .query_params
            .get(key)
            .is_some_and(|slots| slots.contains(slot));
        if !param_allowed && val.contains(needle) {
            return true;
        }
    }
    false
}

pub(crate) fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack.windows(needle.len()).any(|w| w == needle)
}

pub(crate) fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
