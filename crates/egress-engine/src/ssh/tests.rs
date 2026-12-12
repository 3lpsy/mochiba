use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressPlacement, EgressRule, GitSshMatch,
    InjectionPlacement, InjectionSpec, NetworkPolicy, NetworkPolicyMode, PlaceholderFormat,
    ServiceProtocol, SessionId, SshKeyPurpose, TlsInspection,
};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::sync::RwLock;

use super::wire::{SshWriter, read_agent_packet, write_agent_packet};
use super::{
    KnownHosts, SshSigningKey, serve_ssh_agent_connection, validate_sshsig_git,
    verify_ssh_signature,
};
use crate::policy::compile_policy;
use crate::telemetry::NullEventSink;
use crate::{EgressEngine, EgressError, EgressSessionContext, ResolvedSecret, SecretResolver};

struct MapSecrets(BTreeMap<String, String>);

#[async_trait]
impl SecretResolver for MapSecrets {
    async fn resolve(&self, _s: SessionId, slot: &str) -> Result<ResolvedSecret, EgressError> {
        self.0
            .get(slot)
            .cloned()
            .map(ResolvedSecret::from_string)
            .ok_or_else(|| EgressError::SecretUnavailable(slot.into()))
    }
}

fn generate_ed25519_pkcs8_pem() -> (String, Vec<u8>) {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let pem = format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        STANDARD.encode(pkcs8.as_ref()),
        label = "PRIVATE KEY"
    );
    let mut pub_w = SshWriter::new();
    pub_w.write_str("ssh-ed25519");
    pub_w.write_bytes(kp.public_key().as_ref());
    (pem, pub_w.into_bytes())
}

#[test]
fn ssh_key_signs_and_verifies_ed25519_and_rejects_sshsig_misuse() {
    let (pem, pub_blob) = generate_ed25519_pkcs8_pem();
    let key = SshSigningKey::from_pem(&pem).unwrap();
    assert_eq!(key.key_type(), "ssh-ed25519");
    assert_eq!(key.public_blob(), pub_blob.as_slice());
    assert!(key.fingerprint().starts_with("SHA256:"));

    let sig = key.sign(b"hello-ssh").unwrap();
    verify_ssh_signature(&pub_blob, b"hello-ssh", &sig).unwrap();
    assert!(verify_ssh_signature(&pub_blob, b"tampered", &sig).is_err());

    let mut sshsig = b"SSHSIG".to_vec();
    let mut w = SshWriter::new();
    w.write_str("git");
    w.write_bytes(b"");
    w.write_str("sha256");
    w.write_bytes(&[0xaa; 32]);
    sshsig.extend_from_slice(&w.into_bytes());
    assert!(validate_sshsig_git(&sshsig).is_ok());

    // Wrong namespace rejected.
    let mut bad = b"SSHSIG".to_vec();
    let mut wb = SshWriter::new();
    wb.write_str("file");
    wb.write_bytes(b"");
    wb.write_str("sha256");
    wb.write_bytes(&[0xaa; 32]);
    bad.extend_from_slice(&wb.into_bytes());
    assert!(validate_sshsig_git(&bad).is_err());
}

#[test]
fn known_hosts_verifies_pinned_exact_and_rejects_wildcards_and_revoked() {
    let (_pem, host_pub) = generate_ed25519_pkcs8_pem();
    let line = format!("github.com ssh-ed25519 {}", STANDARD.encode(&host_pub));
    let kh = KnownHosts::parse(&line).unwrap();
    assert!(
        kh.verify_host_key("github.com", 22, &host_pub, 1000)
            .is_ok()
    );
    assert!(kh.verify_host_key("evil.com", 22, &host_pub, 1000).is_err());

    assert!(
        KnownHosts::parse(&format!(
            "*.github.com ssh-ed25519 {}",
            STANDARD.encode(&host_pub)
        ))
        .is_err()
    );
    assert!(
        KnownHosts::parse(&format!(
            "@revoked github.com ssh-ed25519 {}",
            STANDARD.encode(&host_pub)
        ))
        .is_err()
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn filtered_agent_enforces_3_opcode_allowlist_session_bind_and_user_restriction() {
    let (client_pem, client_pub) = generate_ed25519_pkcs8_pem();
    let (host_pem, host_pub) = generate_ed25519_pkcs8_pem();
    let host_key = SshSigningKey::from_pem(&host_pem).unwrap();
    let known_hosts_line = format!("github.com ssh-ed25519 {}", STANDARD.encode(&host_pub));

    let policy = NetworkPolicy {
        id: "pol-ssh".into(),
        revision: 1,
        mode: NetworkPolicyMode::DefaultDeny,
        tls: TlsInspection::Passthrough,
        allow: Vec::new(),
        deny: Vec::new(),
        rules: vec![EgressRule {
            id: "gh-ssh".into(),
            label: "GitHub SSH".into(),
            enabled: true,
            matcher: EgressMatch {
                destination: DestinationPattern::Host {
                    name: "github.com".into(),
                },
                protocol: ServiceProtocol::GitSsh,
                ports: vec![22],
                methods: Vec::new(),
                paths: Vec::new(),
                git_ssh: Some(GitSshMatch {
                    allowed_users: vec!["git".into()],
                    known_hosts: known_hosts_line,
                    allow_unbound_host_key: false,
                    key_purpose: SshKeyPurpose::SshAuth,
                    url_aliases: Vec::new(),
                }),
            },
            action: EgressAction::InterceptAndInject {
                injections: vec![InjectionSpec {
                    credential_slot: "github_ssh".into(),
                    placement: InjectionPlacement::GitSshAgent,
                    placeholder_format: PlaceholderFormat::Opaque,
                    scrub_response: true,
                }],
            },
            upstream_ca_pem: None,
            upstream_proxy: None,
        }],
        placement: EgressPlacement::Orchestrator,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: Vec::new(),
    };
    let compiled = compile_policy(policy).unwrap();
    let mut secrets = BTreeMap::new();
    secrets.insert("github_ssh".into(), client_pem);
    let engine = Arc::new(EgressEngine::new(
        Arc::new(MapSecrets(secrets)),
        Arc::new(NullEventSink),
        None,
    ));
    let ctx = Arc::new(EgressSessionContext {
        session_id: SessionId::new(),
        policy: Arc::new(RwLock::new(compiled)),
        bindings: Vec::new(),
        session_ca: None,
        placement: EgressPlacement::Orchestrator,
        upstream_ca_pems: Vec::new(),
        prompt_timeout_seconds: 60,
        policy_label: None,
    });

    let (mut client, server) = tokio::io::duplex(4096);
    let agent_task = tokio::spawn(serve_ssh_agent_connection(server, engine, ctx));

    // 1. Disallowed opcode (17 = ADD_IDENTITY) -> FAILURE (5).
    write_agent_packet(&mut client, &[17, 1, 2, 3])
        .await
        .unwrap();
    assert_eq!(
        read_agent_packet(&mut client).await.unwrap().unwrap(),
        vec![5]
    );

    // 2. REQUEST_IDENTITIES (11) -> IDENTITIES_ANSWER (12) containing 1 key.
    write_agent_packet(&mut client, &[11]).await.unwrap();
    let id_reply = read_agent_packet(&mut client).await.unwrap().unwrap();
    assert_eq!(id_reply[0], 12);

    // 3. session-bind@openssh.com with is_forwarding=1 -> FAILURE (5).
    let session_id = b"ssh-kex-session-id-32bytes------";
    let host_sig = host_key.sign(session_id).unwrap();
    let mut bad_bind = SshWriter::new();
    bad_bind.write_u8(27);
    bad_bind.write_str("session-bind@openssh.com");
    bad_bind.write_bytes(&host_pub);
    bad_bind.write_bytes(session_id);
    bad_bind.write_bytes(&host_sig);
    bad_bind.write_u8(1); // is_forwarding = true
    write_agent_packet(&mut client, &bad_bind.into_bytes())
        .await
        .unwrap();
    assert_eq!(
        read_agent_packet(&mut client).await.unwrap().unwrap(),
        vec![5]
    );

    // 4. Valid session-bind@openssh.com with is_forwarding=0 -> SUCCESS (6).
    let mut ok_bind = SshWriter::new();
    ok_bind.write_u8(27);
    ok_bind.write_str("session-bind@openssh.com");
    ok_bind.write_bytes(&host_pub);
    ok_bind.write_bytes(session_id);
    ok_bind.write_bytes(&host_sig);
    ok_bind.write_u8(0);
    write_agent_packet(&mut client, &ok_bind.into_bytes())
        .await
        .unwrap();
    assert_eq!(
        read_agent_packet(&mut client).await.unwrap().unwrap(),
        vec![6]
    );

    // 5. SIGN_REQUEST with disallowed user "root" -> FAILURE (5).
    let build_sign_req = |user: &str| {
        let mut ua = SshWriter::new();
        ua.write_bytes(session_id);
        ua.write_u8(50);
        ua.write_str(user);
        ua.write_str("ssh-connection");
        ua.write_str("publickey-hostbound-v00@openssh.com");
        ua.write_u8(1);
        ua.write_str("ssh-ed25519");
        ua.write_bytes(&client_pub);
        ua.write_bytes(&host_pub);
        let mut req = SshWriter::new();
        req.write_u8(13);
        req.write_bytes(&client_pub);
        req.write_bytes(&ua.into_bytes());
        req.write_u32(0);
        req.into_bytes()
    };
    write_agent_packet(&mut client, &build_sign_req("root"))
        .await
        .unwrap();
    assert_eq!(
        read_agent_packet(&mut client).await.unwrap().unwrap(),
        vec![5]
    );

    // 6. SIGN_REQUEST with allowed user "git" -> SIGN_RESPONSE (14).
    write_agent_packet(&mut client, &build_sign_req("git"))
        .await
        .unwrap();
    let sign_reply = read_agent_packet(&mut client).await.unwrap().unwrap();
    assert_eq!(sign_reply[0], 14);

    drop(client);
    agent_task.await.unwrap().unwrap();
}

#[test]
fn ssh_key_unwraps_git_credential_json_envelope() {
    let (pem, _) = generate_ed25519_pkcs8_pem();
    let wrapped = serde_json::json!({
        "kind": "ssh_key",
        "private_key": pem,
    })
    .to_string();
    let parsed = SshSigningKey::from_pem(&wrapped).expect("unwrap JSON GitCredentialValue::SshKey");
    assert_eq!(parsed.key_type(), "ssh-ed25519");
}

#[tokio::test]
async fn probe_ssh_stream_extracts_host_key_and_fingerprint() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let (mut client_end, server_end) = tokio::io::duplex(4096);
    let (_, host_pub) = generate_ed25519_pkcs8_pem();
    let expected_fp = super::ssh_fingerprint_sha256(&host_pub);
    let server_pub = host_pub.clone();

    let server_task = tokio::spawn(async move {
        async fn read_pkt(r: &mut BufReader<tokio::io::DuplexStream>) -> Vec<u8> {
            let mut len = [0_u8; 4];
            r.read_exact(&mut len).await.unwrap();
            let mut body = vec![0_u8; u32::from_be_bytes(len) as usize];
            r.read_exact(&mut body).await.unwrap();
            let pad = usize::from(body[0]);
            body[1..body.len() - pad].to_vec()
        }
        async fn send_pkt(w: &mut tokio::io::DuplexStream, payload: &[u8]) {
            let mut pad = (8 - ((5 + payload.len()) % 8)) % 8;
            if pad < 4 {
                pad += 8;
            }
            let len = u32::try_from(1 + payload.len() + pad).unwrap();
            w.write_all(&len.to_be_bytes()).await.unwrap();
            w.write_all(&[u8::try_from(pad).unwrap()]).await.unwrap();
            w.write_all(payload).await.unwrap();
            w.write_all(&vec![0_u8; pad]).await.unwrap();
            w.flush().await.unwrap();
        }
        let mut r = BufReader::new(server_end);
        r.get_mut()
            .write_all(b"SSH-2.0-OpenSSH_9.7\r\n")
            .await
            .unwrap();
        let mut ident = String::new();
        r.read_line(&mut ident).await.unwrap();
        assert!(ident.starts_with("SSH-2.0-"));
        let kexinit = read_pkt(&mut r).await;
        assert_eq!(kexinit[0], 20);
        let mut srv_kex = SshWriter::new();
        srv_kex.write_u8(20);
        for _ in 0..16 {
            srv_kex.write_u8(0);
        }
        send_pkt(r.get_mut(), &srv_kex.into_bytes()).await;
        let ecdh_init = read_pkt(&mut r).await;
        assert_eq!(ecdh_init[0], 30);
        let mut reply = SshWriter::new();
        reply.write_u8(31);
        reply.write_bytes(&server_pub);
        reply.write_bytes(&[0_u8; 32]);
        reply.write_bytes(&[0_u8; 64]);
        send_pkt(r.get_mut(), &reply.into_bytes()).await;
    });

    let result = super::probe_ssh_stream(&mut client_end, "git.example.com", 2222)
        .await
        .expect("probe succeeds");
    server_task.await.unwrap();
    assert_eq!(result.key_type, "ssh-ed25519");
    assert_eq!(result.fingerprint_sha256, expected_fp);
    assert!(
        result
            .known_hosts_line
            .starts_with("[git.example.com]:2222 ssh-ed25519 ")
    );
}
