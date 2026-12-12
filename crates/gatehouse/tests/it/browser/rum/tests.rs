use super::{server::Server, tls::Identity};
use http_body_util::Full;
use hyper::{Response, body::Bytes};
use std::{sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, net::TcpStream};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, crypto::ring::default_provider, pki_types::ServerName},
};

// A browser that navigates away aborts its in-flight requests; the next page load still needs
// the listener.
#[tokio::test]
async fn an_aborted_connection_leaves_the_server_listening() {
    let identity = Identity::collector().unwrap();
    let ca = identity.ca.clone().unwrap();
    let mut server = Server::start(&identity, |_| async {
        Ok(Response::new(Full::new(Bytes::from_static(b"ok"))))
    })
    .await
    .unwrap();
    let port = server.origin.strip_prefix("https://localhost:").unwrap();
    let mut roots = RootCertStore::empty();
    for certificate in rustls_pemfile::certs(&mut ca.as_bytes()) {
        roots.add(certificate.unwrap()).unwrap();
    }
    let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let socket = TcpStream::connect(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    let mut stream = TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), socket)
        .await
        .unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n")
        .await
        .unwrap();
    drop(stream);
    // Wait for the abort to land first, so the request below cannot win the race.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while server.tls.lock().unwrap().other_failures == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "aborted connection was never counted"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(ca.as_bytes()).unwrap())
        .build()
        .unwrap();
    let body = client
        .get(&server.origin)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(body, "ok");
    server.close().await.unwrap();
    assert_eq!(server.tls.lock().unwrap().other_failures, 1);
}
