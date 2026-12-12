use mochiba_gateway::Gateway;
use mochiba_state::Gatehouse;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Certificate, Identity, Server, ServerTlsConfig};
pub(super) async fn serve(
    server: Gatehouse,
) -> (
    String,
    Vec<u8>,
    tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
) {
    let mut params = CertificateParams::new(vec!["test-ca".into()]).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_key = KeyPair::generate().unwrap();
    let ca = CertifiedIssuer::self_signed(params, ca_key).unwrap();
    let key = KeyPair::generate().unwrap();
    let certificate = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = Server::builder()
        .tls_config(
            ServerTlsConfig::new()
                .identity(Identity::from_pem(certificate.pem(), key.serialize_pem()))
                .client_ca_root(Certificate::from_pem(server.authority.ca_certificate_pem()))
                .client_auth_optional(true),
        )
        .unwrap()
        .add_service(Gateway(server));
    let task = tokio::spawn(service.serve_with_incoming(TcpListenerStream::new(listener)));
    (
        format!("https://localhost:{}", address.port()),
        ca.pem().into_bytes(),
        task,
    )
}
