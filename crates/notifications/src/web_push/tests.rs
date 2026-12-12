use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gatehouse_wire::{MAX_PUSH_PAYLOAD_BYTES, SessionId, WebPushEventKind, WebPushPayload};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as VerifyKey},
};
use std::{
    net::IpAddr,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
};

struct Len(usize);
impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn vapid_keypair_creates_reloads_and_enforces_private_permissions() {
    let dir = private_dir();
    let key_path = dir.path().join("vapid.key");

    let first =
        VapidKeyPair::load_or_create(&key_path, "https://gatehouse.example".into()).unwrap();
    let meta = std::fs::metadata(&key_path).unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);

    let reloaded =
        VapidKeyPair::load_or_create(&key_path, "https://gatehouse.example".into()).unwrap();
    assert_eq!(first.public_key_b64(), reloaded.public_key_b64());
    let pub_bytes = URL_SAFE_NO_PAD.decode(first.public_key_b64()).unwrap();
    assert_eq!(pub_bytes.len(), 65);
    assert_eq!(pub_bytes[0], 0x04);

    // Refuse group/world-readable key file.
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(VapidKeyPair::load_or_create(&key_path, "https://gatehouse.example".into()).is_err());
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();

    // Refuse symlink via O_NOFOLLOW.
    let link_path = dir.path().join("vapid-link.key");
    symlink(&key_path, &link_path).unwrap();
    assert!(VapidKeyPair::load_or_create(&link_path, "https://gatehouse.example".into()).is_err());

    // Refuse non-private parent directory.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(VapidKeyPair::load_or_create(&key_path, "https://gatehouse.example".into()).is_err());
}

#[test]
fn vapid_subject_validation_and_es256_jwt_verification() {
    for valid in [
        "https://gatehouse.example",
        "https://gatehouse.example/contact",
        "mailto:ops@gatehouse.example",
        "mailto:gatehouse@localhost",
    ] {
        assert!(
            validate_vapid_subject(valid).is_ok(),
            "should accept {valid}"
        );
    }
    for invalid in [
        "",
        "http://gatehouse.example",
        "https://user:pass@gatehouse.example",
        "https://gatehouse.example#frag",
        "https://gatehouse.example with space",
        "mailto:missing-at",
        "mailto:@example.com",
        "mailto:ops@",
        "mailto:ops@bad..example",
        "mailto:ops@example.com\n",
        &format!("https://{}.example", "a".repeat(260)),
    ] {
        assert!(
            validate_vapid_subject(invalid).is_err(),
            "should reject {invalid:?}"
        );
    }

    let dir = private_dir();
    let keys = VapidKeyPair::load_or_create(
        &dir.path().join("vapid.key"),
        "mailto:ops@example.com".into(),
    )
    .unwrap();
    let header_value = keys
        .authorization_header("https://fcm.googleapis.com", 1_700_000_000, 3600)
        .unwrap();
    let rest = header_value.strip_prefix("vapid t=").unwrap();
    let (jwt, pub_b64) = rest.split_once(", k=").unwrap();
    assert_eq!(pub_b64, keys.public_key_b64());

    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let jwt_header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(jwt_header["typ"], "JWT");
    assert_eq!(jwt_header["alg"], "ES256");

    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(claims["aud"], "https://fcm.googleapis.com");
    assert_eq!(claims["exp"], 1_700_003_600);
    assert_eq!(claims["sub"], "mailto:ops@example.com");

    let pub_bytes = URL_SAFE_NO_PAD.decode(pub_b64).unwrap();
    let sig_bytes = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    assert_eq!(sig_bytes.len(), 64);
    let signing_input = format!("{}.{}", parts[0], parts[1]);
    VerifyKey::new(&ECDSA_P256_SHA256_FIXED, &pub_bytes)
        .verify(signing_input.as_bytes(), &sig_bytes)
        .expect("VAPID ES256 signature must verify");
}

#[test]
fn rfc8291_appendix_a_test_vector_matches_byte_for_byte() {
    // Official RFC 8291 Appendix A test vector inputs and expected output.
    let plaintext = b"When I grow up, I want to be a watermelon";
    let ua_public: [u8; 65] = URL_SAFE_NO_PAD
        .decode(
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
        )
        .unwrap()
        .try_into()
        .unwrap();
    let as_public: [u8; 65] = URL_SAFE_NO_PAD
        .decode(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8",
        )
        .unwrap()
        .try_into()
        .unwrap();
    let ecdh_secret: [u8; 32] = URL_SAFE_NO_PAD
        .decode("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs")
        .unwrap()
        .try_into()
        .unwrap();
    let auth_secret: [u8; 16] = URL_SAFE_NO_PAD
        .decode("BTBZMqHH6r4Tts7J_aSIgg")
        .unwrap()
        .try_into()
        .unwrap();
    let salt: [u8; 16] = URL_SAFE_NO_PAD
        .decode("DGv6ra1nlYgDCS1FRnbzlw")
        .unwrap()
        .try_into()
        .unwrap();

    let encrypted = encrypt_with_inputs(
        plaintext,
        &ua_public,
        &as_public,
        &ecdh_secret,
        &auth_secret,
        &salt,
    )
    .unwrap();

    // Expected RFC 8291 Appendix A ciphertext body (86-byte header + 58-byte sealed record = 144 bytes).
    let expected = URL_SAFE_NO_PAD
        .decode(concat!(
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27ml",
            "mlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPT",
            "pK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
        ))
        .unwrap();
    assert_eq!(encrypted.len(), 144);
    assert_eq!(encrypted, expected);
}

#[test]
fn live_ecdh_encrypt_and_decrypt_round_trip_and_key_rejection() {
    let rng = SystemRandom::new();
    let ua_private = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let ua_public: [u8; 65] = ua_private
        .compute_public_key()
        .unwrap()
        .as_ref()
        .try_into()
        .unwrap();
    let auth_secret = [0x5Au8; 16];

    let validated = validate_keys(
        &URL_SAFE_NO_PAD.encode(ua_public),
        &URL_SAFE_NO_PAD.encode(auth_secret),
    )
    .unwrap();
    assert_eq!(validated.p256dh, ua_public);

    let payload = WebPushPayload {
        title: "Approval needed".into(),
        body: "Fix payment retry bug".into(),
        event_type: WebPushEventKind::ApprovalRequested,
        session_id: Some(SessionId::new()),
        url: format!("/sessions/{}", SessionId::new()),
    };
    let plaintext = serde_json::to_vec(&payload).unwrap();
    let ciphertext = encrypt_aes128gcm(&plaintext, &ua_public, &auth_secret).unwrap();

    // Independently decrypt the RFC 8291 aes128gcm message using ua_private.
    let salt: [u8; 16] = ciphertext[..16].try_into().unwrap();
    assert_eq!(
        u32::from_be_bytes(ciphertext[16..20].try_into().unwrap()),
        4096
    );
    assert_eq!(ciphertext[20], 65);
    let as_public = &ciphertext[21..86];
    let mut sealed = ciphertext[86..].to_vec();

    let ecdh = agree_ephemeral(
        ua_private,
        &UnparsedPublicKey::new(&ECDH_P256, as_public),
        <[u8]>::to_vec,
    )
    .unwrap();
    let prk_key = Salt::new(HKDF_SHA256, &auth_secret).extract(&ecdh);
    let mut ikm = [0u8; 32];
    prk_key
        .expand(
            &[b"WebPush: info\0", ua_public.as_slice(), as_public],
            Len(32),
        )
        .unwrap()
        .fill(&mut ikm)
        .unwrap();
    let prk = Salt::new(HKDF_SHA256, &salt).extract(&ikm);
    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
        .unwrap()
        .fill(&mut cek)
        .unwrap();
    let mut nonce = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
        .unwrap()
        .fill(&mut nonce)
        .unwrap();

    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
    let decrypted = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut sealed,
        )
        .unwrap();
    assert_eq!(decrypted.last(), Some(&0x02));
    let decoded: WebPushPayload =
        serde_json::from_slice(&decrypted[..decrypted.len() - 1]).unwrap();
    assert_eq!(decoded, payload);

    // Reject oversized payload.
    let oversized = vec![b'a'; MAX_PUSH_PAYLOAD_BYTES + 1];
    assert!(encrypt_aes128gcm(&oversized, &ua_public, &auth_secret).is_err());

    // Reject bad key lengths, bad prefix, off-curve point, and bad auth length.
    let auth_ok = URL_SAFE_NO_PAD.encode(auth_secret);
    let mut wrong_prefix = ua_public;
    wrong_prefix[0] = 0x02;
    assert!(validate_keys(&URL_SAFE_NO_PAD.encode(wrong_prefix), &auth_ok).is_err());
    assert!(validate_keys(&URL_SAFE_NO_PAD.encode([0x04; 32]), &auth_ok).is_err());

    let mut off_curve = [0u8; 65];
    off_curve[0] = 0x04;
    off_curve[64] = 1; // (0, 1) is not on P-256: y^2 != x^3 - 3x + b.
    assert!(validate_keys(&URL_SAFE_NO_PAD.encode(off_curve), &auth_ok).is_err());

    assert!(
        validate_keys(
            &URL_SAFE_NO_PAD.encode(ua_public),
            &URL_SAFE_NO_PAD.encode([1u8; 15]),
        )
        .is_err()
    );
}

#[test]
fn endpoint_validation_and_ssrf_ip_filtering() {
    for valid in [
        "https://fcm.googleapis.com/fcm/send/token-123",
        "https://updates.push.services.mozilla.com/wpush/v2/abc",
        "https://web.push.apple.com/QAbc123",
        "https://1.1.1.1/push",
    ] {
        assert!(
            validate_endpoint_url(valid, false).is_ok(),
            "should accept {valid}"
        );
    }

    for invalid in [
        "",
        "http://fcm.googleapis.com/fcm/send/abc",
        "https://user:pass@fcm.googleapis.com/push",
        "https://fcm.googleapis.com/push#frag",
        "https://fcm.googleapis.com:8443/push",
        "https://localhost/push",
        "https://sub.localhost/push",
        "https://service.local/push",
        "https://metadata.internal/push",
        "https://intranet/push",
        "https://127.0.0.1/push",
        "https://10.0.0.1/push",
        "https://172.16.0.1/push",
        "https://192.168.1.1/push",
        "https://169.254.169.254/latest/meta-data",
        "https://100.64.0.1/push",
        "https://[::1]/push",
        "https://[fc00::1]/push",
        "https://[fe80::1]/push",
        "https://[::ffff:127.0.0.1]/push",
        "https://[::ffff:169.254.169.254]/push",
        &format!("https://fcm.googleapis.com/{}", "a".repeat(2050)),
    ] {
        assert!(
            validate_endpoint_url(invalid, false).is_err(),
            "should reject {invalid}"
        );
    }

    for private_ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.20.0.1",
        "192.168.0.1",
        "169.254.169.254",
        "100.127.255.254",
        "0.0.0.0",
        "240.0.0.1",
        "::1",
        "fd00::1",
        "fe80::1",
        "::ffff:10.0.0.1",
        "2001:db8::1",
    ] {
        let addr: IpAddr = private_ip.parse().unwrap();
        assert!(!is_public(addr), "should treat {private_ip} as non-public");
    }
    assert!(is_public("8.8.8.8".parse().unwrap()));
    assert!(is_public("2606:4700:4700::1111".parse().unwrap()));
}

#[tokio::test]
async fn dns_resolution_rejects_empty_and_private_resolved_addresses() {
    use std::net::SocketAddr;

    // Empty or mixed public+private resolved answers must be rejected.
    assert!(ensure_all_public_addrs(&[]).is_err());
    let public_addr: SocketAddr = "1.1.1.1:443".parse().unwrap();
    let loopback_addr: SocketAddr = "127.0.0.1:443".parse().unwrap();
    let private_v6: SocketAddr = "[fd00::1]:443".parse().unwrap();
    assert!(ensure_all_public_addrs(&[public_addr]).is_ok());
    assert!(ensure_all_public_addrs(&[public_addr, loopback_addr]).is_err());
    assert!(ensure_all_public_addrs(&[private_v6]).is_err());

    // Direct IP and non-public URLs are rejected by resolve_public_addrs / resolve_and_pin_client.
    let loopback_url = url::Url::parse("https://127.0.0.1/push").unwrap();
    assert!(resolve_public_addrs(&loopback_url, false).await.is_err());
    assert!(
        resolve_and_pin_client(&loopback_url, std::time::Duration::from_secs(1), false)
            .await
            .is_err()
    );
    let public_ip_url = url::Url::parse("https://1.1.1.1/push").unwrap();
    assert!(
        resolve_public_addrs(&public_ip_url, false)
            .await
            .unwrap()
            .is_none()
    );
}
