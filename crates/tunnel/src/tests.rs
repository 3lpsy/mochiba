use crate::*;
use gatehouse_wire::{ActorId, ProfileId, RequestId, ServiceProtocol, SessionId};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn grant() -> RelayGrant {
    RelayGrant {
        id: RequestId::new(),
        scope: RelayScope {
            actor_id: ActorId::new(),
            profile_id: ProfileId::new(),
            workspace_id: Some("workspace".into()),
            placement_id: Some("placement".into()),
            orchestrator_id: "worker".into(),
            connection_id: RequestId::new(),
            route_id: "internal-git".into(),
            route_revision: 1,
            egress: RelayEgress::Gatehouse,
            purpose: RelayPurpose::WorkspaceArtifact {
                artifact_id: "bundle".into(),
                sha256: "a".repeat(64),
                workspace_revision: 1,
            },
        },
        expires_at_unix_ms: now() + 10_000,
        limits: RelayLimits {
            max_bytes: 1024 * 1024,
            idle_timeout_ms: 1000,
            write_timeout_ms: 1000,
            max_connections: 1,
        },
    }
}

fn preview_grant(session_id: SessionId, port: u16) -> RelayGrant {
    RelayGrant {
        id: RequestId::new(),
        scope: RelayScope {
            actor_id: ActorId::new(),
            profile_id: ProfileId::new(),
            workspace_id: None,
            placement_id: None,
            orchestrator_id: "worker".into(),
            connection_id: RequestId::new(),
            route_id: format!("preview-{port}"),
            route_revision: 1,
            egress: RelayEgress::Orchestrator,
            purpose: RelayPurpose::SessionPreview {
                session_id,
                port,
                protocol: ServiceProtocol::Http,
            },
        },
        expires_at_unix_ms: now() + 60_000,
        limits: RelayLimits {
            max_bytes: 1024 * 1024,
            idle_timeout_ms: 1000,
            write_timeout_ms: 1000,
            max_connections: 4,
        },
    }
}

fn now() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn installed(grant: &RelayGrant) -> (Arc<RelayAuthority>, ActorId) {
    let controller = ActorId::new();
    let authority = Arc::new(RelayAuthority::new(controller, 4).unwrap());
    authority.install(controller, grant.clone()).unwrap();
    (authority, controller)
}

#[tokio::test]
async fn grants_bind_owner_workspace_purpose_route_and_connection_and_cannot_be_widened() {
    let grant = grant();
    let (authority, controller) = installed(&grant);
    assert!(matches!(
        authority.install(ActorId::new(), grant.clone()),
        Err(RelayError::Denied)
    ));
    for scope in [
        RelayScope {
            actor_id: ActorId::new(),
            ..grant.scope.clone()
        },
        RelayScope {
            workspace_id: Some("other".into()),
            ..grant.scope.clone()
        },
        RelayScope {
            placement_id: Some("other".into()),
            ..grant.scope.clone()
        },
        RelayScope {
            connection_id: RequestId::new(),
            ..grant.scope.clone()
        },
        RelayScope {
            route_revision: 2,
            ..grant.scope.clone()
        },
        RelayScope {
            egress: RelayEgress::Orchestrator,
            ..grant.scope.clone()
        },
        RelayScope {
            purpose: RelayPurpose::RuntimeService {
                session_id: SessionId::new(),
                service_id: "git".into(),
                service_revision: 1,
                policy_id: "network".into(),
                policy_revision: 1,
            },
            ..grant.scope.clone()
        },
    ] {
        assert!(matches!(
            authority.acquire(grant.id, &scope),
            Err(RelayError::Denied)
        ));
    }
    let mut changed = grant.clone();
    changed.limits.max_bytes += 1;
    assert!(matches!(
        authority.install(controller, changed),
        Err(RelayError::Denied)
    ));
    let permit = authority.acquire(grant.id, &grant.scope).unwrap();
    assert!(matches!(
        authority.acquire(grant.id, &grant.scope),
        Err(RelayError::Capacity)
    ));
    drop(permit);
    authority.revoke(controller, grant.id).unwrap();
    authority.install(controller, grant.clone()).unwrap();
    assert!(matches!(
        authority.acquire(grant.id, &grant.scope),
        Err(RelayError::Revoked)
    ));
}

#[tokio::test]
async fn half_close_delivers_response_after_request_eof() {
    let grant = grant();
    let (authority, _) = installed(&grant);
    let permit = authority.acquire(grant.id, &grant.scope).unwrap();
    let (mut client, left) = tokio::io::duplex(64);
    let (right, mut service) = tokio::io::duplex(64);
    let relay = tokio::spawn(permit.relay(left, right));
    let server = tokio::spawn(async move {
        let mut request = Vec::new();
        service.read_to_end(&mut request).await.unwrap();
        assert_eq!(request, b"request");
        service.write_all(b"response").await.unwrap();
        service.shutdown().await.unwrap();
    });
    client.write_all(b"request").await.unwrap();
    client.shutdown().await.unwrap();
    let mut response = Vec::new();
    client.read_to_end(&mut response).await.unwrap();
    assert_eq!(response, b"response");
    server.await.unwrap();
    assert_eq!(
        relay.await.unwrap().unwrap(),
        RelayUsage {
            sent_bytes: 7,
            received_bytes: 8
        }
    );
}

#[tokio::test]
async fn revocation_expiry_and_idle_close_established_streams() {
    for reason in ["revoked", "expired", "idle"] {
        let mut grant = grant();
        if reason == "expired" {
            grant.expires_at_unix_ms = now() + 100;
        }
        if reason == "idle" {
            grant.limits.idle_timeout_ms = 30;
        }
        let (authority, controller) = installed(&grant);
        let permit = authority.acquire(grant.id, &grant.scope).unwrap();
        let (mut client, left) = tokio::io::duplex(64);
        let (right, _service) = tokio::io::duplex(64);
        let relay = tokio::spawn(permit.relay(left, right));
        if reason == "revoked" {
            authority.revoke(controller, grant.id).unwrap();
        }
        let result = tokio::time::timeout(Duration::from_secs(2), relay)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            (reason, result),
            ("revoked", Err(RelayError::Revoked))
                | ("expired", Err(RelayError::Expired))
                | ("idle", Err(RelayError::Idle))
        ));
        assert_eq!(client.read(&mut [0_u8; 1]).await.unwrap(), 0);
    }
}

#[tokio::test]
async fn blocked_writes_and_byte_limits_do_not_buffer_unbounded_input() {
    for is_limit in [false, true] {
        let mut grant = grant();
        grant.limits.write_timeout_ms = 30;
        if is_limit {
            grant.limits.max_bytes = 1;
        }
        let (authority, _) = installed(&grant);
        let permit = authority.acquire(grant.id, &grant.scope).unwrap();
        let (mut client, left) = tokio::io::duplex(64);
        let (right, _service) = tokio::io::duplex(1);
        let relay = tokio::spawn(permit.relay(left, right));
        let writer = tokio::spawn(async move { client.write_all(&vec![42; 256 * 1024]).await });
        let result = tokio::time::timeout(Duration::from_secs(2), relay)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            (is_limit, result),
            (true, Err(RelayError::ByteLimit)) | (false, Err(RelayError::WriteTimeout))
        ));
        assert!(writer.await.unwrap().is_err());
    }
}

#[tokio::test]
async fn cancelling_relay_closes_sockets_and_releases_capacity() {
    let grant = grant();
    let (authority, _) = installed(&grant);
    let permit = authority.acquire(grant.id, &grant.scope).unwrap();
    let (mut client, left) = tokio::io::duplex(64);
    let (right, _service) = tokio::io::duplex(64);
    let task = tokio::spawn(permit.relay(left, right));
    task.abort();
    let _ = task.await;
    assert_eq!(client.read(&mut [0; 1]).await.unwrap(), 0);
    assert!(authority.acquire(grant.id, &grant.scope).is_ok());
}

#[tokio::test]
async fn invalid_service_and_artifact_scopes_are_rejected_before_installation() {
    let mut grant = grant();
    let controller = ActorId::new();
    let authority = RelayAuthority::new(controller, 1).unwrap();
    grant.scope.route_id = "http://untrusted.example:22".into();
    assert!(matches!(
        authority.install(controller, grant.clone()),
        Err(RelayError::Invalid(_))
    ));
    grant.scope.route_id = "route".into();
    grant.limits.max_bytes = 0;
    assert!(matches!(
        authority.install(controller, grant.clone()),
        Err(RelayError::Invalid(_))
    ));
    // WorkspaceArtifact still requires workspace_id and placement_id.
    let mut missing_ws = crate::tests::grant();
    missing_ws.scope.workspace_id = None;
    assert!(matches!(
        authority.install(controller, missing_ws),
        Err(RelayError::Invalid(_))
    ));
    let mut privileged_preview = preview_grant(SessionId::new(), 80);
    assert!(matches!(
        authority.install(controller, privileged_preview.clone()),
        Err(RelayError::Invalid(_))
    ));
    privileged_preview.scope.purpose = RelayPurpose::SessionPreview {
        session_id: SessionId::new(),
        port: 3000,
        protocol: ServiceProtocol::Https,
    };
    assert!(matches!(
        authority.install(controller, privileged_preview),
        Err(RelayError::Invalid(_))
    ));
}

#[tokio::test]
async fn session_preview_allows_optional_workspace_idempotent_reinstall_and_revoke_session() {
    let session_a = SessionId::new();
    let session_b = SessionId::new();
    let grant_a1 = preview_grant(session_a, 3000);
    let grant_a2 = preview_grant(session_a, 5173);
    let grant_b = preview_grant(session_b, 8000);
    let controller = ActorId::new();
    let authority = RelayAuthority::new(controller, 8).unwrap();
    authority.install(controller, grant_a1.clone()).unwrap();
    // Idempotent re-install with identical expires_at_unix_ms succeeds.
    authority.install(controller, grant_a1.clone()).unwrap();
    authority.install(controller, grant_a2.clone()).unwrap();
    authority.install(controller, grant_b.clone()).unwrap();

    let permit_a1 = authority.acquire(grant_a1.id, &grant_a1.scope).unwrap();
    let permit_a2 = authority.acquire(grant_a2.id, &grant_a2.scope).unwrap();
    let permit_b = authority.acquire(grant_b.id, &grant_b.scope).unwrap();

    let (_c1, l1) = tokio::io::duplex(64);
    let (r1, _s1) = tokio::io::duplex(64);
    let (_c2, l2) = tokio::io::duplex(64);
    let (r2, _s2) = tokio::io::duplex(64);
    let (mut cb, lb) = tokio::io::duplex(64);
    let (rb, mut sb) = tokio::io::duplex(64);

    let relay_a1 = tokio::spawn(permit_a1.relay(l1, r1));
    let relay_a2 = tokio::spawn(permit_a2.relay(l2, r2));
    let relay_b = tokio::spawn(permit_b.relay(lb, rb));

    assert!(matches!(
        authority.revoke_session(ActorId::new(), session_a),
        Err(RelayError::Denied)
    ));
    authority.revoke_session(controller, session_a).unwrap();

    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), relay_a1)
            .await
            .unwrap()
            .unwrap(),
        Err(RelayError::Revoked)
    ));
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(2), relay_a2)
            .await
            .unwrap()
            .unwrap(),
        Err(RelayError::Revoked)
    ));

    // Session B remains unaffected and passes bytes cleanly.
    cb.write_all(b"ok").await.unwrap();
    let mut buf = [0_u8; 2];
    sb.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ok");
    drop(cb);
    drop(sb);
    let _ = relay_b.await;
}

#[test]
fn revoked_grants_do_not_exhaust_active_capacity() {
    let controller = ActorId::new();
    let authority = RelayAuthority::new(controller, 8).unwrap();
    let session = SessionId::new();
    let mut last_revoked = None;
    for _ in 0..1_200 {
        let g = preview_grant(session, 3000);
        authority.install(controller, g.clone()).unwrap();
        authority.revoke(controller, g.id).unwrap();
        last_revoked = Some(g);
    }
    let fresh = preview_grant(session, 3000);
    authority.install(controller, fresh.clone()).unwrap();
    assert!(authority.acquire(fresh.id, &fresh.scope).is_ok());

    let revoked = last_revoked.unwrap();
    assert!(authority.install(controller, revoked.clone()).is_ok());
    assert!(matches!(
        authority.acquire(revoked.id, &revoked.scope),
        Err(RelayError::Revoked)
    ));
}
