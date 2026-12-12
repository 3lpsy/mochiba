use super::persist::{
    maybe_create_connection, persist_session_repo_link, resolve_or_create_remote,
    validate_publish_request,
};
use crate::{forge_error, push::export_session_bundle};
use gatehouse_wire::{
    ActorId, PublishRepositoryRequest, PublishRepositoryResponse, SessionAction, SessionId,
};
use mochiba_conversations::ConversationCheckpointsRecords as _;
use mochiba_forge::is_clone_host_affinity_valid;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    service::{digest, now},
};
use mochiba_workspaces::WorkspaceBindings as _;
use serde::{Deserialize, Serialize};
use std::future::Future;
use url::Url;

#[derive(Serialize, Deserialize)]
struct PublishReceipt {
    actor: ActorId,
    session: SessionId,
    digest: String,
    started: u64,
    finished: Option<u64>,
    response: Option<PublishRepositoryResponse>,
}

pub trait GitPublish {
    fn publish_local_repository(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &PublishRepositoryRequest,
    ) -> impl Future<Output = Result<PublishRepositoryResponse, ServerError>> + Send;
}

impl GitPublish for Gatehouse {
    async fn publish_local_repository(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &PublishRepositoryRequest,
    ) -> Result<PublishRepositoryResponse, ServerError> {
        let record = self
            .checkpoint_access(actor, session, SessionAction::BrowseFiles)
            .await?;
        self.checkpoint_access(actor, session, SessionAction::WriteFiles)
            .await?;
        self.checkpoint_access(actor, session, SessionAction::Terminal)
            .await?;
        self.ensure_session_workspace_access(actor, &record).await?;
        self.ensure_session_workspace_runtime_access(actor, &record)
            .await?;
        let profile_id = record.start.request.profile_id;
        validate_publish_request(request)?;

        let receipt_id = request.request_id.to_string();
        let req_hash = digest(&serde_json::to_vec(request).map_err(|_| ServerError::Invalid)?);
        let mut receipt = PublishReceipt {
            actor: actor.actor_id,
            session,
            digest: req_hash,
            started: now(),
            finished: None,
            response: None,
        };
        {
            let _lock = self.mutation.lock().await;
            if let Some(doc) = self
                .store
                .get("forge_publish_receipts", &receipt_id)
                .await?
            {
                let old: PublishReceipt =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                return if old.actor == receipt.actor
                    && old.session == session
                    && old.digest == receipt.digest
                    && let Some(resp) = old.response
                {
                    Ok(resp)
                } else {
                    Err(ServerError::Conflict)
                };
            }
            self.save("forge_publish_receipts", &receipt_id, None, &receipt)
                .await?;
        }
        let mut remote_started = false;
        let outcome = run_publish(
            self,
            actor,
            session,
            profile_id,
            request,
            &mut remote_started,
        )
        .await;
        let _lock = self.mutation.lock().await;
        if let Some(doc) = self
            .store
            .get("forge_publish_receipts", &receipt_id)
            .await?
        {
            if outcome.is_err() && !remote_started {
                // Remove in-progress receipt on pre-remote failures so retries are not poisoned.
                let _ = self
                    .store
                    .apply(vec![gatehouse_store::Change {
                        kind: "forge_publish_receipts".into(),
                        id: receipt_id,
                        expected_revision: Some(doc.revision),
                        value: None,
                    }])
                    .await;
            } else {
                receipt.finished = Some(now());
                if let Ok(ref resp) = outcome {
                    receipt.response = Some(resp.clone());
                }
                let _ = self
                    .save(
                        "forge_publish_receipts",
                        &receipt_id,
                        Some(doc.revision),
                        &receipt,
                    )
                    .await;
            }
        }
        outcome
    }
}

async fn run_publish(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    profile_id: gatehouse_wire::ProfileId,
    request: &PublishRepositoryRequest,
    remote_started: &mut bool,
) -> Result<PublishRepositoryResponse, ServerError> {
    let _permit = server
        .git_push_slots
        .try_acquire()
        .map_err(|_| ServerError::Unavailable)?;
    // Export and verify the bounded bundle BEFORE creating any remote repository.
    let bundle = export_session_bundle(server, actor, session, &request.head, false).await?;
    let vault = server.vault()?;
    let access = gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    };
    let (clone_url, api_url, web_url, api_base_url) =
        resolve_or_create_remote(server, access, profile_id, request, remote_started).await?;
    // Validate target clone_url SSRF and host affinity BEFORE resolving push credentials.
    let clone_parsed = Url::parse(&clone_url).map_err(|_| ServerError::Invalid)?;
    if let Some(base) = &api_base_url
        && !is_clone_host_affinity_valid(base, &clone_parsed)
    {
        return Err(ServerError::Forbidden);
    }
    let pinned_addrs =
        mochiba_forge::ssrf::resolve_and_validate_addrs(&clone_parsed, &server.git_outbound_policy)
            .await
            .map_err(|e| forge_error(&e))?;
    let push_cred_id = request
        .push_credential_id
        .as_deref()
        .or(request.api_credential_id.as_deref())
        .ok_or(ServerError::Invalid)?;
    let (username, token) = vault
        .resolve_forge_push(
            access,
            push_cred_id,
            &clone_url,
            profile_id,
            request.push_username.as_deref(),
        )
        .await?;
    let repo =
        orch_workspace_git::Repository::parse(&clone_url).map_err(|_| ServerError::Invalid)?;
    *remote_started = true;
    orch_workspace_git::push_bundle_with_options(
        bundle.path(),
        &repo,
        &request.branch,
        &request.head,
        orch_workspace_git::GitCredentials::HttpsToken { username, token },
        orch_workspace_git::PushOptions {
            ca_pem: server.git_outbound_policy.extra_ca_pem.clone(),
            pinned_addrs: Some(pinned_addrs),
        },
    )
    .await
    .map_err(|_| ServerError::Conflict)?;
    persist_session_repo_link(server, actor.actor_id, session, profile_id, &clone_url).await?;
    let connection_id = if request.create_connection {
        maybe_create_connection(
            server,
            actor,
            profile_id,
            request,
            &clone_url,
            api_url.clone(),
        )
        .await?
    } else {
        None
    };
    Ok(PublishRepositoryResponse {
        repository: clone_url,
        api: api_url,
        web_url,
        branch: request.branch.clone(),
        head: request.head.clone(),
        connection_id,
    })
}
