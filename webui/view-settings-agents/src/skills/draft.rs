use gatehouse_webui_api::{CredentialRecord, Document};
use gatehouse_wire::{AssetKind, AssetPlacement, AssetRefreshPolicy, CachedSkill, SkillDefinition};

use super::status::asset_fetch_recipients;
use super::validate::{
    build_skill_source, is_valid_asset_id, slugify_asset_id, unpack_skill_source,
    validate_destination, validate_sha256,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SkillDraft {
    pub id: String,
    pub id_manually_edited: bool,
    pub name: String,
    pub source_kind: String,
    pub asset_kind: AssetKind,
    pub placement: AssetPlacement,
    pub target: String,
    pub content: String,
    pub url: String,
    pub revision: String,
    pub path: String,
    pub refresh_policy: AssetRefreshPolicy,
    pub credential_id: String,
    pub expected_sha256: String,
    pub is_approved: bool,
    pub enabled: bool,
    pub expected: Option<u64>,
}

impl Default for SkillDraft {
    fn default() -> Self {
        Self {
            id: gatehouse_wire::RequestId::new().to_string(),
            id_manually_edited: false,
            name: String::new(),
            source_kind: "inline".into(),
            asset_kind: AssetKind::Skill,
            placement: AssetPlacement::Harness,
            target: String::new(),
            content: String::new(),
            url: String::new(),
            revision: "main".into(),
            path: String::new(),
            refresh_policy: AssetRefreshPolicy::Manual,
            credential_id: String::new(),
            expected_sha256: String::new(),
            is_approved: false,
            enabled: true,
            expected: None,
        }
    }
}

impl SkillDraft {
    pub(super) fn from_record(row: &Document<CachedSkill>) -> Self {
        let def = &row.value.definition;
        let (source_kind, content, url, revision, path) = unpack_skill_source(&def.source);
        Self {
            id: row.id.clone(),
            id_manually_edited: true,
            name: def.name.clone(),
            source_kind,
            asset_kind: def.kind,
            placement: def.placement,
            target: def.target.clone().unwrap_or_default(),
            content,
            url,
            revision,
            path,
            refresh_policy: def.refresh_policy,
            credential_id: def.credential_id.clone().unwrap_or_default(),
            expected_sha256: def.expected_sha256.clone().unwrap_or_default(),
            is_approved: def.is_approved,
            enabled: def.enabled,
            expected: Some(row.revision),
        }
    }

    pub(super) fn is_editing(&self) -> bool {
        self.expected.is_some()
    }

    pub(super) fn is_remote(&self) -> bool {
        self.source_kind != "inline"
    }

    pub(super) fn is_sha256_required(&self) -> bool {
        self.is_remote()
            && self.asset_kind == AssetKind::Plugin
            && self.refresh_policy == AssetRefreshPolicy::OnAttach
    }

    pub(super) fn set_name(&mut self, name: String) {
        self.name = name;
        if !self.is_editing() && !self.id_manually_edited && self.credential_id.is_empty() {
            let slug = slugify_asset_id(&self.name);
            if !slug.is_empty() {
                self.id = slug;
            }
        }
    }

    pub(super) fn set_id(&mut self, id: String) {
        if !self.is_editing() {
            self.id = id;
            self.id_manually_edited = true;
        }
    }

    pub(super) fn set_asset_kind(&mut self, kind: AssetKind) {
        self.asset_kind = kind;
        if kind == AssetKind::Skill {
            self.placement = AssetPlacement::Harness;
        } else if self.placement == AssetPlacement::Harness {
            self.placement = AssetPlacement::Home;
        }
    }

    /// Selects an asset credential and aligns `Asset ID` to a scoped recipient while creating.
    pub(super) fn set_credential(
        &mut self,
        credential_id: String,
        credentials: &[CredentialRecord],
    ) {
        self.credential_id = credential_id;
        if self.is_editing() || self.credential_id.is_empty() {
            return;
        }
        let Some(record) = credentials
            .iter()
            .find(|record| record.metadata.id == self.credential_id)
        else {
            return;
        };
        let recipients = asset_fetch_recipients(record);
        let current = self.id.trim();
        if let Some(first) = recipients.first().copied()
            && !first.is_empty()
            && !recipients.contains(&current)
        {
            self.id = first.to_owned();
            self.id_manually_edited = true;
        }
    }

    pub(super) fn credential_mismatch(&self, credentials: &[CredentialRecord]) -> Option<String> {
        if !self.is_remote() || self.credential_id.is_empty() {
            return None;
        }
        let record = credentials
            .iter()
            .find(|item| item.metadata.id == self.credential_id)?;
        let recipients = asset_fetch_recipients(record);
        if recipients.is_empty() {
            return Some(
                "Selected credential is not scoped for remote asset fetch (requires ASSET_AUTH)."
                    .to_owned(),
            );
        }
        if !record.metadata.is_active {
            return Some(
                "Selected credential is inactive. Activate it in Secrets or pick another."
                    .to_owned(),
            );
        }
        let id = self.id.trim();
        (!recipients.contains(&id)).then(|| {
            format!(
                "Credential \"{}\" is scoped to Asset ID \"{}\", which does not match \"{id}\".",
                record.metadata.label,
                recipients.join(", ")
            )
        })
    }

    pub(super) fn build_definition(
        &self,
        credentials: &[CredentialRecord],
    ) -> Result<SkillDefinition, String> {
        let id = self.id.trim();
        let name = self.name.trim();
        if !is_valid_asset_id(id) {
            return Err("Asset ID must use 1 to 128 ASCII letters, numbers, '_' or '-'.".into());
        }
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err("Enter a name between 1 and 128 characters.".into());
        }
        if let Some(mismatch) = self.credential_mismatch(credentials) {
            return Err(mismatch);
        }
        let (placement, target) =
            validate_destination(self.asset_kind, self.placement, &self.target)?;
        let is_remote = self.is_remote();
        let expected_sha256 = validate_sha256(is_remote, &self.expected_sha256)?;
        if self.asset_kind == AssetKind::Plugin {
            if !self.is_approved {
                return Err("Executable plugin assets require explicit approval.".into());
            }
            if is_remote
                && self.refresh_policy == AssetRefreshPolicy::OnAttach
                && expected_sha256.is_none()
            {
                return Err("On-attach remote plugins require an Expected SHA-256 pin.".into());
            }
        }
        let source = build_skill_source(
            &self.source_kind,
            &self.url,
            &self.revision,
            &self.path,
            &self.content,
        );
        let credential_id = (is_remote && !self.credential_id.trim().is_empty())
            .then(|| self.credential_id.trim().to_owned());
        Ok(SkillDefinition {
            id: id.to_owned(),
            name: name.to_owned(),
            source,
            enabled: self.enabled,
            kind: self.asset_kind,
            placement,
            target,
            refresh_policy: if is_remote {
                self.refresh_policy
            } else {
                AssetRefreshPolicy::Manual
            },
            credential_id,
            expected_sha256,
            is_approved: self.asset_kind == AssetKind::Plugin && self.is_approved,
        })
    }
}
