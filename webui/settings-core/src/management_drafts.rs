use gatehouse_webui_api::{
    Document, Provider, ProviderAccount, RateCard, Team, TeamRecord, Versioned,
};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct ManagementDrafts {
    pub workspace_secret: Option<WorkspaceSecretReturn>,
    pub connection_return: Option<ConnectionReturn>,
    pub providers: BTreeMap<String, ProviderDraft>,
    pub accounts: BTreeMap<String, AccountDraft>,
    pub teams: BTreeMap<String, TeamDraft>,
    pub ratecards: BTreeMap<String, RateCardDraft>,
    pub workspaces: BTreeMap<String, WorkspaceDraft>,
}
#[derive(Clone)]
pub struct WorkspaceDraft {
    pub value: gatehouse_workspace::Workspace,
    pub baseline: gatehouse_workspace::Workspace,
    pub revision: Option<u64>,
}
#[derive(Clone)]
pub struct ProviderDraft {
    pub record: Versioned<Provider>,
    pub baseline: Provider,
    pub models: String,
}
#[derive(Clone)]
pub struct AccountDraft {
    pub record: Versioned<ProviderAccount>,
    pub baseline: ProviderAccount,
}
#[derive(Clone)]
pub struct TeamDraft {
    pub record: TeamRecord,
    pub baseline: Team,
}
#[derive(Clone)]
pub struct RateCardDraft {
    pub record: Document<RateCard>,
    pub baseline: RateCard,
    pub rates: BTreeMap<String, String>,
}
impl ManagementDrafts {
    pub fn is_dirty(&self) -> bool {
        self.workspaces
            .values()
            .any(|draft| draft.value != draft.baseline)
            || self.providers.values().any(|draft| {
                draft.record.value != draft.baseline || draft.models != model_text(&draft.baseline)
            })
            || self
                .accounts
                .values()
                .any(|draft| draft.record.value != draft.baseline)
            || self
                .teams
                .values()
                .any(|draft| draft.record.team != draft.baseline)
            || self.ratecards.values().any(|draft| {
                draft.record.value != draft.baseline
                    || draft.rates
                        != draft
                            .baseline
                            .rates
                            .iter()
                            .map(|rate| {
                                (
                                    rate.category.clone(),
                                    rate.micro_units_per_token.to_string(),
                                )
                            })
                            .collect()
            })
    }
}
pub fn model_text(provider: &Provider) -> String {
    provider
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnectionKind {
    Provider,
    Credential,
}
#[derive(Clone)]
pub struct ConnectionReturn {
    pub key: String,
    pub kind: ConnectionKind,
}
pub fn finish_connection(
    drafts: &mut ManagementDrafts,
    kind: ConnectionKind,
    id: Option<String>,
) -> Option<crate::navigation::Route> {
    let pending = drafts
        .connection_return
        .as_ref()
        .filter(|pending| pending.kind == kind)?
        .clone();
    drafts.connection_return = None;
    if let Some(id) = id
        && let Some(account) = drafts.accounts.get_mut(&pending.key)
    {
        match kind {
            ConnectionKind::Provider => {
                account.record.value.provider_id = id;
                account.record.value.credential_id.clear();
            }
            ConnectionKind::Credential => account.record.value.credential_id = id,
        }
    }
    Some(if pending.key == "new" {
        crate::navigation::Route::Record {
            page: "accounts".into(),
            id: "new".into(),
        }
    } else {
        crate::navigation::Route::EditRecord {
            page: "accounts".into(),
            id: pending.key,
        }
    })
}

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct WorkspaceSecretReturn {
    pub key: String,
    pub repository: String,
    pub profiles: std::collections::BTreeSet<gatehouse_wire::ProfileId>,
    pub credential_id: Option<String>,
}
pub fn finish_workspace_secret(
    drafts: &mut ManagementDrafts,
    saved: bool,
) -> Option<crate::navigation::Route> {
    let pending = drafts.workspace_secret.take()?;
    if saved
        && let Some(workspace) = drafts.workspaces.get_mut(&pending.key)
        && let gatehouse_workspace::WorkspaceSource::Git { credential_id, .. } =
            &mut workspace.value.source
    {
        *credential_id = pending.credential_id;
    }
    Some(if pending.key == "new" {
        crate::navigation::Route::Record {
            page: "workspaces".into(),
            id: "new".into(),
        }
    } else {
        crate::navigation::Route::EditRecord {
            page: "workspaces".into(),
            id: pending.key,
        }
    })
}
