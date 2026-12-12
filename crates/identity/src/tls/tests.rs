use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gatehouse_wire::ProfileId;
use rcgen::{CertificateParams, KeyPair};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::{IdentityAuthority, MachineIdentity, generate_csr, mtls_server_config};

#[tokio::test]
async fn localhost_mtls_authenticates_bound_identity_and_rejects_wrong_keys() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let directory = tempfile::TempDir::new().unwrap();
    let authority = Arc::new(
        IdentityAuthority::load_or_create(directory.path().join("identity"), now).unwrap(),
    );
    let identity = MachineIdentity {
        orchestrator_id: uuid::Uuid::now_v7(),
        profile_id: ProfileId::new(),
    };
    let request = generate_csr().unwrap();
    let client = authority
        .issue_client(
            &request.certificate_request_pem,
            identity,
            now,
            Duration::from_hours(1),
        )
        .unwrap();
    let key = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    assert!(
        mtls_server_config(
            &server.pem(),
            request.private_key_pem.expose_secret(),
            authority.ca_certificate_pem()
        )
        .is_err()
    );
    let config = mtls_server_config(
        &server.pem(),
        &key.serialize_pem(),
        authority.ca_certificate_pem(),
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let peer_authority = authority.clone();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut tls = TlsAcceptor::from(Arc::new(config))
            .accept(socket)
            .await
            .unwrap();
        let leaf = &tls.get_ref().1.peer_certificates().unwrap()[0];
        let verified = peer_authority.verify_peer(leaf, now).unwrap();
        let mut byte = [0u8];
        tls.read_exact(&mut byte).await.unwrap();
        assert_eq!(byte, [7]);
        verified.binding
    });
    let mut roots = RootCertStore::empty();
    roots.add(server.der().clone()).unwrap();
    let client_config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_client_auth_cert(
                vec![CertificateDer::from(client.certificate_der)],
                PrivateKeyDer::from_pem_slice(request.private_key_pem.expose_secret().as_bytes())
                    .unwrap(),
            )
            .unwrap();
    let socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let mut tls = TlsConnector::from(Arc::new(client_config))
        .connect(ServerName::try_from("localhost").unwrap(), socket)
        .await
        .unwrap();
    tls.write_all(&[7]).await.unwrap();
    assert_eq!(task.await.unwrap(), identity);
}
