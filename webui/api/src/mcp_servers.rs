use gatehouse_wire::ExternalMcpServer;
use serde::Serialize;

use crate::{ApiError, Client, Revision, Versioned};

#[derive(Serialize)]
struct DeleteMcpServerRequest {
    expected_revision: u64,
}

#[derive(Serialize)]
struct ApproveMcpServerRequest {
    expected_revision: u64,
    approved: bool,
}

#[derive(serde::Deserialize)]
struct DeletedResponse {
    #[allow(dead_code)]
    deleted: bool,
}

impl Client {
    /// Lists external MCP servers visible to the signed-in user.
    pub async fn mcp_servers(&self) -> Result<Vec<Versioned<ExternalMcpServer>>, ApiError> {
        self.get("/api/v1/mcp-servers").await
    }

    /// Fetches a single external MCP server catalog entry by ID.
    pub async fn mcp_server(&self, id: &str) -> Result<Versioned<ExternalMcpServer>, ApiError> {
        self.get(&format!(
            "/api/v1/mcp-servers/{}",
            crate::request::segment(id)?
        ))
        .await
    }

    /// Creates or updates an external MCP server catalog entry with optimistic revision control.
    pub async fn put_mcp_server(
        &self,
        id: &str,
        request: &Revision<ExternalMcpServer>,
    ) -> Result<Versioned<ExternalMcpServer>, ApiError> {
        self.put(
            &format!("/api/v1/mcp-servers/{}", crate::request::segment(id)?),
            request,
        )
        .await
    }

    /// Deletes an external MCP server catalog entry (fails with 409 if referenced by a profile).
    pub async fn delete_mcp_server(
        &self,
        id: &str,
        expected_revision: u64,
    ) -> Result<(), ApiError> {
        let _: DeletedResponse = self
            .delete_json(
                &format!("/api/v1/mcp-servers/{}", crate::request::segment(id)?),
                &DeleteMcpServerRequest { expected_revision },
            )
            .await?;
        Ok(())
    }

    /// Explicitly approves or revokes approval for an external MCP server catalog entry.
    pub async fn approve_mcp_server(
        &self,
        id: &str,
        expected_revision: u64,
        approved: bool,
    ) -> Result<Versioned<ExternalMcpServer>, ApiError> {
        self.post(
            &format!(
                "/api/v1/mcp-servers/{}/approve",
                crate::request::segment(id)?
            ),
            &ApproveMcpServerRequest {
                expected_revision,
                approved,
            },
        )
        .await
    }
}
