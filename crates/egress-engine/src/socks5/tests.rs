use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::protocol::{Socks5Request, handshake_socks5};

#[tokio::test]
async fn socks5_handshake_authenticates_and_parses_domain_connect() {
    let (mut client, mut server) = tokio::io::duplex(1024);
    let server_task =
        tokio::spawn(async move { handshake_socks5(&mut server, Some(("sess", "secret"))).await });

    // Greeting offering user/pass auth (0x02)
    client.write_all(&[0x05, 0x01, 0x02]).await.unwrap();
    let mut method = [0_u8; 2];
    client.read_exact(&mut method).await.unwrap();
    assert_eq!(method, [0x05, 0x02]);

    // RFC 1929 auth
    let mut auth = vec![0x01, 4];
    auth.extend_from_slice(b"sess");
    auth.push(6);
    auth.extend_from_slice(b"secret");
    client.write_all(&auth).await.unwrap();
    let mut auth_rep = [0_u8; 2];
    client.read_exact(&mut auth_rep).await.unwrap();
    assert_eq!(auth_rep, [0x01, 0x00]);

    // CONNECT github.com:443
    let host = b"github.com";
    let mut req = vec![0x05, 0x01, 0x00, 0x03, u8::try_from(host.len()).unwrap()];
    req.extend_from_slice(host);
    req.extend_from_slice(&443_u16.to_be_bytes());
    client.write_all(&req).await.unwrap();

    let parsed = server_task.await.unwrap().unwrap();
    assert_eq!(
        parsed,
        Socks5Request {
            host: "github.com".into(),
            port: 443
        }
    );
}

#[tokio::test]
async fn socks5_rejects_bind_command_and_wrong_password() {
    let (mut client, mut server) = tokio::io::duplex(1024);
    let server_task =
        tokio::spawn(async move { handshake_socks5(&mut server, Some(("sess", "right"))).await });
    client.write_all(&[0x05, 0x01, 0x02]).await.unwrap();
    let mut m = [0_u8; 2];
    client.read_exact(&mut m).await.unwrap();
    let mut auth = vec![0x01, 4];
    auth.extend_from_slice(b"sess");
    auth.push(5);
    auth.extend_from_slice(b"wrong");
    client.write_all(&auth).await.unwrap();
    assert!(server_task.await.unwrap().is_err());

    // Test BIND rejection (cmd = 0x02)
    let (mut client2, mut server2) = tokio::io::duplex(1024);
    let server_task2 = tokio::spawn(async move { handshake_socks5(&mut server2, None).await });
    client2.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut m2 = [0_u8; 2];
    client2.read_exact(&mut m2).await.unwrap();
    client2
        .write_all(&[0x05, 0x02, 0x00, 0x01, 1, 2, 3, 4, 0, 80])
        .await
        .unwrap();
    assert!(server_task2.await.unwrap().is_err());
}
