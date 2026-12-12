use super::{CLIENT, FakeIdp, claims, query};
use crate::{Config, OidcError, OidcProvider, ProviderFailure, transport::HttpClient};
use http_body_util::Full;
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use orch_runtime::SecretString;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use serde_json::json;
use std::{fs, path::PathBuf, sync::Arc};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
};

fn pem(label: &str, body: &str) -> String {
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
}

fn generate_ca() -> CertifiedIssuer<'static, KeyPair> {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
    ];
    CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap()
}

fn tls_server_config(ca: &CertifiedIssuer<'_, KeyPair>) -> Arc<ServerConfig> {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["127.0.0.1".into()]).unwrap();
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let leaf = params.signed_by(&key, ca).unwrap();
    let chain: Vec<CertificateDer<'static>> = vec![leaf.der().clone(), ca.der().clone()];
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, PrivatePkcs8KeyDer::from(key.serialize_der()).into())
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

async fn start_tls_idp(
    ca: &CertifiedIssuer<'_, KeyPair>,
    idp: Arc<FakeIdp>,
) -> (String, oneshot::Sender<()>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!(
        "https://127.0.0.1:{}",
        listener.local_addr().unwrap().port()
    );
    let acceptor = TlsAcceptor::from(tls_server_config(ca));
    let (stop_tx, mut stop_rx) = oneshot::channel();
    let server_origin = origin.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => {
                    let Ok((socket, _)) = accepted else { break };
                    let acceptor = acceptor.clone();
                    let idp = idp.clone();
                    let origin = server_origin.clone();
                    tokio::spawn(async move {
                        let Ok(stream) = acceptor.accept(socket).await else { return };
                        let service = service_fn(move |request: Request<Incoming>| {
                            let idp = idp.clone();
                            let origin = origin.clone();
                            async move {
                                Ok::<_, hyper::Error>(respond_tls(&idp, &origin, request.uri().path()))
                            }
                        });
                        let _ = http1::Builder::new()
                            .keep_alive(false)
                            .serve_connection(TokioIo::new(stream), service)
                            .await;
                    });
                }
            }
        }
    });
    (origin, stop_tx, task)
}

fn respond_tls(idp: &FakeIdp, origin: &str, path: &str) -> Response<Full<Bytes>> {
    let body = if path == "/.well-known/openid-configuration" {
        serde_json::to_vec(&json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/authorize"),
            "token_endpoint": format!("{origin}/token"),
            "jwks_uri": format!("{origin}/keys"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["EdDSA"],
        }))
        .unwrap()
    } else {
        let request = openidconnect::http::Request::builder()
            .uri(format!("{origin}{path}"))
            .body(Vec::new())
            .unwrap();
        idp.respond(request).unwrap().into_body()
    };
    Response::builder()
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)))
        .unwrap()
}

fn tls_config(issuer_url: &str, ca_file: Option<PathBuf>) -> Config {
    Config {
        issuer_url: issuer_url.into(),
        client_id: CLIENT.into(),
        client_secret: Some(SecretString::new("private-client-secret")),
        redirect_url: "https://gatehouse.example/auth/oidc/callback".into(),
        ca_file,
    }
}

#[test]
fn ca_file_accepts_valid_bundles_and_enforces_certificate_limit() {
    let ca_pem = generate_ca().pem();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oidc-ca.pem");
    assert!(HttpClient::new(None).is_ok());
    assert!(matches!(
        HttpClient::new(Some(&path)),
        Err(OidcError::Invalid(_))
    ));
    fs::write(&path, ca_pem.as_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert!(HttpClient::new(Some(&path)).is_ok());
    fs::write(&path, [b" \r\n".as_slice(), ca_pem.as_bytes()].concat()).unwrap();
    assert!(HttpClient::new(Some(&path)).is_ok());
    fs::write(&path, ca_pem.repeat(16)).unwrap();
    assert!(HttpClient::new(Some(&path)).is_ok());
    fs::write(&path, ca_pem.repeat(17)).unwrap();
    assert!(matches!(
        HttpClient::new(Some(&path)),
        Err(OidcError::Invalid(_))
    ));
}

#[test]
fn ca_file_rejects_malformed_oversized_and_non_certificate_files_without_leaking() {
    let ca_pem = generate_ca().pem();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("private-ca-canary.pem");
    let mut invalid = vec![
        Vec::new(),
        b" \r\n".to_vec(),
        vec![b' '; 65_537],
        vec![0xff],
        pem("CERTIFICATE", "AA==").into_bytes(),
        [ca_pem.as_bytes(), pem("CERTIFICATE", "AA==").as_bytes()].concat(),
        b"-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n".to_vec(),
        b"-----BEGIN CERTIFICATE-----\nAA==\n".to_vec(),
        [ca_pem.as_bytes(), b"private-ca-canary"].concat(),
    ];
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "PUBLIC KEY",
        "X509 CRL",
    ] {
        invalid.push([ca_pem.as_bytes(), pem(label, "AA==").as_bytes()].concat());
    }
    for bytes in invalid {
        fs::write(&path, bytes).unwrap();
        let error = HttpClient::new(Some(&path)).err().unwrap();
        assert!(matches!(error, OidcError::Invalid(_)));
        assert!(!error.to_string().contains("private-ca-canary"));
    }
}

#[cfg(unix)]
#[test]
fn ca_file_allows_symlinks_and_rejects_directories_and_fifos() {
    use std::os::unix::fs::symlink;

    let ca_pem = generate_ca().pem();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oidc-ca.pem");
    fs::write(&path, ca_pem.as_bytes()).unwrap();
    let link = directory.path().join("projected-ca.pem");
    symlink(&path, &link).unwrap();
    assert!(HttpClient::new(Some(&link)).is_ok());
    assert!(matches!(
        HttpClient::new(Some(directory.path())),
        Err(OidcError::Invalid(_))
    ));
    let fifo = directory.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(matches!(
        HttpClient::new(Some(&fifo)),
        Err(OidcError::Invalid(_))
    ));
}

#[tokio::test]
async fn discover_and_finish_trust_private_ca_and_reject_untrusted_issuer() {
    let ca = generate_ca();
    let other_ca = generate_ca();
    let idp = FakeIdp::new();
    let (origin, stop, task) = start_tls_idp(&ca, idp.clone()).await;
    let directory = tempfile::tempdir().unwrap();
    let trusted_path = directory.path().join("trusted-ca.pem");
    let other_path = directory.path().join("other-ca.pem");
    let invalid_path = directory.path().join("invalid-ca.pem");
    fs::write(&trusted_path, ca.pem().as_bytes()).unwrap();
    fs::write(&other_path, other_ca.pem().as_bytes()).unwrap();
    fs::write(&invalid_path, b"not a pem certificate").unwrap();

    assert!(matches!(
        OidcProvider::discover(tls_config(&origin, None)).await,
        Err(OidcError::Unavailable(ProviderFailure::Request(_)))
    ));
    assert!(matches!(
        OidcProvider::discover(tls_config(&origin, Some(other_path))).await,
        Err(OidcError::Unavailable(ProviderFailure::Request(_)))
    ));
    assert!(matches!(
        OidcProvider::discover(tls_config(&origin, Some(invalid_path))).await,
        Err(OidcError::Invalid(_))
    ));

    let provider = OidcProvider::discover(tls_config(&origin, Some(trusted_path)))
        .await
        .unwrap();
    let auth = provider.begin().unwrap();
    let mut payload = claims(&query(&auth.url)["nonce"]);
    payload["iss"] = json!(origin);
    idp.set_token(&payload);
    let identity = provider.finish("tls-code", auth.pending).await.unwrap();
    assert_eq!(identity.issuer, origin);
    assert_eq!(identity.subject, "stable-subject");

    let _ = stop.send(());
    task.await.unwrap();
}
