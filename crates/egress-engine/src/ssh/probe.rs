//! Pure-Rust SSH-2 TOFU host key prober using X25519 key exchange framing.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gatehouse_wire::SshHostKeyProbeResult;
use ring::agreement::{EphemeralPrivateKey, X25519};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::key::ssh_fingerprint_sha256;
use super::wire::{SshReader, SshWriter};
use crate::EgressError;

const SSH_MSG_KEXINIT: u8 = 20;
const SSH_MSG_KEX_ECDH_INIT: u8 = 30;
const SSH_MSG_KEX_ECDH_REPLY: u8 = 31;
const MAX_SSH_PACKET_BYTES: usize = 64 * 1024;
const CLIENT_IDENT: &str = "SSH-2.0-MochibaHostProbe\r\n";

/// Probes an SSH-2 server for its public host key and SHA-256 fingerprint without authenticating.
pub async fn probe_ssh_host_key(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<SshHostKeyProbeResult, EgressError> {
    let canonical_host = host.trim().to_ascii_lowercase();
    if canonical_host.is_empty() || port == 0 {
        return Err(EgressError::SshProtocol(
            "host and non-zero port are required".into(),
        ));
    }
    tokio::time::timeout(timeout, async move {
        let stream = TcpStream::connect((canonical_host.as_str(), port)).await?;
        probe_ssh_stream(stream, &canonical_host, port).await
    })
    .await
    .map_err(|_| EgressError::SshProtocol("SSH host key probe timed out".into()))?
}

/// Runs the SSH-2 TOFU host key exchange over any async byte stream (used by tests and TCP).
pub async fn probe_ssh_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    host: &str,
    port: u16,
) -> Result<SshHostKeyProbeResult, EgressError> {
    let mut reader = BufReader::new(stream);
    reader.get_mut().write_all(CLIENT_IDENT.as_bytes()).await?;
    reader.get_mut().flush().await?;

    read_server_ident(&mut reader).await?;
    send_ssh_packet(reader.get_mut(), &build_kexinit()?).await?;
    wait_for_packet(&mut reader, SSH_MSG_KEXINIT).await?;

    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&X25519, &rng)
        .map_err(|_| EgressError::SshProtocol("failed generating ephemeral X25519 key".into()))?;
    let pub_key = priv_key
        .compute_public_key()
        .map_err(|_| EgressError::SshProtocol("failed deriving X25519 public key".into()))?;
    let mut init = SshWriter::new();
    init.write_u8(SSH_MSG_KEX_ECDH_INIT);
    init.write_bytes(pub_key.as_ref());
    send_ssh_packet(reader.get_mut(), &init.into_bytes()).await?;

    let reply = wait_for_packet(&mut reader, SSH_MSG_KEX_ECDH_REPLY).await?;
    let mut r = SshReader::new(&reply);
    let _msg_type = r.read_u8()?;
    let host_key_blob = r.read_bytes()?;
    if host_key_blob.is_empty() || host_key_blob.len() > 8192 {
        return Err(EgressError::SshProtocol(
            "server returned invalid host key blob".into(),
        ));
    }
    let mut key_reader = SshReader::new(host_key_blob);
    let key_type = key_reader.read_str()?.to_owned();
    if !key_type
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'@'))
    {
        return Err(EgressError::SshProtocol(
            "server returned malformed SSH key type".into(),
        ));
    }
    let fingerprint_sha256 = ssh_fingerprint_sha256(host_key_blob);
    let host_token = if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    };
    let known_hosts_line = format!("{host_token} {key_type} {}", STANDARD.encode(host_key_blob));
    Ok(SshHostKeyProbeResult {
        host: host.to_owned(),
        port,
        key_type,
        fingerprint_sha256,
        known_hosts_line,
    })
}

async fn read_server_ident<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<String, EgressError> {
    let mut line = String::new();
    for _ in 0..32 {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 || line.len() > 512 {
            return Err(EgressError::SshProtocol(
                "EOF or oversized SSH server identification".into(),
            ));
        }
        if line.starts_with("SSH-2.0-") {
            return Ok(line);
        }
    }
    Err(EgressError::SshProtocol(
        "SSH-2.0 identification banner not received".into(),
    ))
}

fn build_kexinit() -> Result<Vec<u8>, EgressError> {
    let rng = SystemRandom::new();
    let mut cookie = [0_u8; 16];
    rng.fill(&mut cookie)
        .map_err(|_| EgressError::SshProtocol("RNG failed for SSH KEXINIT".into()))?;
    let mut w = SshWriter::new();
    w.write_u8(SSH_MSG_KEXINIT);
    for byte in cookie {
        w.write_u8(byte);
    }
    w.write_str("curve25519-sha256,curve25519-sha256@libssh.org");
    w.write_str("ssh-ed25519,ecdsa-sha2-nistp256,rsa-sha2-512,rsa-sha2-256,ssh-rsa");
    w.write_str("chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes128-ctr");
    w.write_str("chacha20-poly1305@openssh.com,aes256-gcm@openssh.com,aes128-ctr");
    w.write_str("hmac-sha2-256,hmac-sha2-512");
    w.write_str("hmac-sha2-256,hmac-sha2-512");
    w.write_str("none");
    w.write_str("none");
    w.write_str("");
    w.write_str("");
    w.write_u8(0);
    w.write_u32(0);
    Ok(w.into_bytes())
}

async fn send_ssh_packet<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), EgressError> {
    let unpadded = 5 + payload.len();
    let mut pad_len = (8 - (unpadded % 8)) % 8;
    if pad_len < 4 {
        pad_len += 8;
    }
    let packet_len = u32::try_from(1 + payload.len() + pad_len)
        .map_err(|_| EgressError::SshProtocol("SSH packet too large".into()))?;
    let pad_byte = u8::try_from(pad_len)
        .map_err(|_| EgressError::SshProtocol("invalid SSH padding".into()))?;
    writer.write_all(&packet_len.to_be_bytes()).await?;
    writer.write_all(&[pad_byte]).await?;
    writer.write_all(payload).await?;
    writer.write_all(&vec![0_u8; pad_len]).await?;
    writer.flush().await?;
    Ok(())
}

async fn wait_for_packet<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    expected_type: u8,
) -> Result<Vec<u8>, EgressError> {
    for _ in 0..8 {
        let mut len_buf = [0_u8; 4];
        reader.read_exact(&mut len_buf).await?;
        let packet_len = usize::try_from(u32::from_be_bytes(len_buf))
            .map_err(|_| EgressError::SshProtocol("packet length overflow".into()))?;
        if !(2..=MAX_SSH_PACKET_BYTES).contains(&packet_len) {
            return Err(EgressError::SshProtocol(
                "SSH packet length out of bounds".into(),
            ));
        }
        let mut body = vec![0_u8; packet_len];
        reader.read_exact(&mut body).await?;
        let pad_len = usize::from(body[0]);
        if 1 + pad_len >= packet_len {
            return Err(EgressError::SshProtocol(
                "invalid SSH packet padding".into(),
            ));
        }
        let payload = &body[1..packet_len - pad_len];
        if payload.first().copied() == Some(expected_type) {
            return Ok(payload.to_vec());
        }
    }
    Err(EgressError::SshProtocol(format!(
        "expected SSH message type {expected_type}"
    )))
}
