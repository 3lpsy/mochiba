use std::future::Future;

use gatehouse_store::Change;
use gatehouse_wire::{
    CredentialAuditAction, EnsureValid, ExternalMcpServer, is_valid_mcp_server_id,
};

use crate::mcp_servers::helpers::{
    allowed_mcp_ids_for_actor, is_referenced_by_any_profile, is_tool_filter_widened, is_visible,
    record_audit_best_effort, saved_audit_detail,
};
use crate::mcp_servers::validation::{
    MCP_SERVERS_KIND, ensure_mcp_server_bindings, ensure_profile_mcp_server_refs,
};
use crate::{Gatehouse, Principal, Profile, ServerError, Versioned};

pub trait McpServerCatalog {
    fn list_mcp_servers(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<ExternalMcpServer>>, ServerError>> + Send;

    fn get_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<ExternalMcpServer>, ServerError>> + Send;

    fn put_mcp_server(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        server: ExternalMcpServer,
    ) -> impl Future<Output = Result<Versioned<ExternalMcpServer>, ServerError>> + Send;

    fn approve_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
        approved: bool,
    ) -> impl Future<Output = Result<Versioned<ExternalMcpServer>, ServerError>> + Send;

    fn delete_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;

    fn ensure_profile_mcp_servers(
        &self,
        profile: &Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl McpServerCatalog for Gatehouse {
    async fn list_mcp_servers(
        &self,
        actor: &Principal,
    ) -> Result<Vec<Versioned<ExternalMcpServer>>, ServerError> {
        let permitted = if actor.is_admin {
            None
        } else {
            Some(allowed_mcp_ids_for_actor(self, actor).await?)
        };
        let mut after = None;
        let mut items = Vec::new();
        loop {
            let page = self
                .store
                .list_page(MCP_SERVERS_KIND, after.as_deref(), 200)
                .await?;
            for document in page.documents {
                let value: ExternalMcpServer =
                    serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
                if is_visible(actor, permitted.as_ref(), &value) {
                    items.push(Versioned {
                        revision: document.revision,
                        value,
                    });
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(items)
    }

    async fn get_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<ExternalMcpServer>, ServerError> {
        if !is_valid_mcp_server_id(id) {
            return Err(ServerError::Invalid);
        }
        let (doc, value): (_, ExternalMcpServer) = self.document(MCP_SERVERS_KIND, id).await?;
        if !actor.is_admin {
            let permitted = allowed_mcp_ids_for_actor(self, actor).await?;
            if !is_visible(actor, Some(&permitted), &value) {
                return Err(ServerError::NotFound);
            }
        }
        Ok(Versioned {
            revision: doc.revision,
            value,
        })
    }

    async fn put_mcp_server(
        &self,
        actor: &Principal,
        expected_revision: Option<u64>,
        mut server: ExternalMcpServer,
    ) -> Result<Versioned<ExternalMcpServer>, ServerError> {
        actor.ensure_admin()?;
        let _guard = self.mutation.lock().await;
        server.ensure_valid().map_err(|_| ServerError::Invalid)?;
        ensure_mcp_server_bindings(self, actor, &server).await?;
        if let Some(existing_doc) = self.store.get(MCP_SERVERS_KIND, &server.id).await? {
            if expected_revision != Some(existing_doc.revision) {
                return Err(ServerError::Conflict);
            }
            let prior: ExternalMcpServer =
                serde_json::from_value(existing_doc.value).map_err(|_| ServerError::Unavailable)?;
            // Approval can only be granted via explicit POST /approve so McpServerApproved is always audited.
            let changed_sensitive = prior.transport != server.transport
                || prior.env_credentials != server.env_credentials
                || prior.header_credentials != server.header_credentials
                || is_tool_filter_widened(&prior, &server);
            if !prior.approved || changed_sensitive {
                server.approved = false;
            }
        } else {
            if expected_revision.is_some() {
                return Err(ServerError::Conflict);
            }
            // Newly created servers always start unapproved until explicitly approved via POST /approve.
            server.approved = false;
        }
        let detail = saved_audit_detail(&server);
        self.save(MCP_SERVERS_KIND, &server.id, expected_revision, &server)
            .await?;
        record_audit_best_effort(
            self,
            actor,
            CredentialAuditAction::McpServerSaved,
            &server.id,
            &detail,
        )
        .await;
        let (doc, saved): (_, ExternalMcpServer) =
            self.document(MCP_SERVERS_KIND, &server.id).await?;
        Ok(Versioned {
            revision: doc.revision,
            value: saved,
        })
    }

    async fn approve_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
        approved: bool,
    ) -> Result<Versioned<ExternalMcpServer>, ServerError> {
        actor.ensure_admin()?;
        if !is_valid_mcp_server_id(id) {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (doc, mut server): (_, ExternalMcpServer) = self.document(MCP_SERVERS_KIND, id).await?;
        if doc.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        if approved {
            server.ensure_valid().map_err(|_| ServerError::Invalid)?;
            ensure_mcp_server_bindings(self, actor, &server).await?;
        }
        server.approved = approved;
        self.save(MCP_SERVERS_KIND, id, Some(expected_revision), &server)
            .await?;
        let detail = format!(
            "transport={} approved={approved}",
            server.transport.kind_name()
        );
        record_audit_best_effort(
            self,
            actor,
            CredentialAuditAction::McpServerApproved,
            id,
            &detail,
        )
        .await;
        let (updated, value): (_, ExternalMcpServer) = self.document(MCP_SERVERS_KIND, id).await?;
        Ok(Versioned {
            revision: updated.revision,
            value,
        })
    }

    async fn delete_mcp_server(
        &self,
        actor: &Principal,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        if !is_valid_mcp_server_id(id) {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let (doc, _): (_, ExternalMcpServer) = self.document(MCP_SERVERS_KIND, id).await?;
        if doc.revision != expected_revision {
            return Err(ServerError::Conflict);
        }
        if is_referenced_by_any_profile(self, id).await? {
            return Err(ServerError::Conflict);
        }
        self.store
            .apply(vec![Change {
                kind: MCP_SERVERS_KIND.into(),
                id: id.into(),
                expected_revision: Some(expected_revision),
                value: None,
            }])
            .await?;
        self.changed.notify_waiters();
        record_audit_best_effort(
            self,
            actor,
            CredentialAuditAction::McpServerDeleted,
            id,
            "deleted",
        )
        .await;
        Ok(())
    }

    async fn ensure_profile_mcp_servers(&self, profile: &Profile) -> Result<(), ServerError> {
        ensure_profile_mcp_server_refs(self, profile).await
    }
}
