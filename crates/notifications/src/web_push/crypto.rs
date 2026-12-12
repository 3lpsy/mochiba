use crate::web_push::WebPushError;
use base64::{
    Engine as _,
    alphabet::URL_SAFE,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose},
};
use gatehouse_wire::{MAX_PUSH_PAYLOAD_BYTES, PUSH_AUTH_BYTES, PUSH_P256DH_BYTES};
use ring::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    digest::{SHA256, digest},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
};
use zeroize::Zeroizing;

const RECORD_SIZE: u32 = 4096;
const CONTENT_CODING_HEADER_LEN: usize = 16 + 4 + 1 + PUSH_P256DH_BYTES;

const URL_SAFE_INDIFFERENT: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Decoded and curve-validated client subscription encryption keys.
pub struct ValidatedPushKeys {
    pub p256dh: [u8; PUSH_P256DH_BYTES],
    pub auth: Zeroizing<[u8; PUSH_AUTH_BYTES]>,
    pub p256dh_b64: String,
    pub auth_b64: Zeroizing<String>,
}

struct KeyLen(usize);

impl KeyType for KeyLen {
    fn len(&self) -> usize {
        self.0
    }
}

/// Decode base64url `p256dh` + `auth` and verify `p256dh` lies on the NIST P-256 curve.
pub fn validate_keys(p256dh_b64: &str, auth_b64: &str) -> Result<ValidatedPushKeys, WebPushError> {
    let p256dh_vec = URL_SAFE_INDIFFERENT
        .decode(p256dh_b64)
        .map_err(|_| WebPushError::InvalidKeys)?;
    if p256dh_vec.len() != PUSH_P256DH_BYTES || p256dh_vec[0] != 0x04 {
        return Err(WebPushError::InvalidKeys);
    }
    let auth_vec = Zeroizing::new(
        URL_SAFE_INDIFFERENT
            .decode(auth_b64)
            .map_err(|_| WebPushError::InvalidKeys)?,
    );
    if auth_vec.len() != PUSH_AUTH_BYTES {
        return Err(WebPushError::InvalidKeys);
    }
    let mut p256dh = [0u8; PUSH_P256DH_BYTES];
    p256dh.copy_from_slice(&p256dh_vec);
    let mut auth = Zeroizing::new([0u8; PUSH_AUTH_BYTES]);
    auth.copy_from_slice(&auth_vec);

    // Run a throwaway ECDH agreement so ring validates the point is on P-256 and non-identity.
    let rng = SystemRandom::new();
    let probe =
        EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| WebPushError::Crypto)?;
    agree_ephemeral(probe, &UnparsedPublicKey::new(&ECDH_P256, &p256dh), |_| ())
        .map_err(|_| WebPushError::InvalidKeys)?;

    Ok(ValidatedPushKeys {
        p256dh,
        p256dh_b64: general_purpose::URL_SAFE_NO_PAD.encode(p256dh),
        auth_b64: Zeroizing::new(general_purpose::URL_SAFE_NO_PAD.encode(*auth)),
        auth,
    })
}

/// Encrypt a Web Push message using RFC 8291 + RFC 8188 `aes128gcm` with fresh randomness.
pub fn encrypt_aes128gcm(
    plaintext: &[u8],
    ua_public: &[u8; PUSH_P256DH_BYTES],
    auth_secret: &[u8; PUSH_AUTH_BYTES],
) -> Result<Vec<u8>, WebPushError> {
    if plaintext.len() > MAX_PUSH_PAYLOAD_BYTES {
        return Err(WebPushError::PayloadTooLarge);
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| WebPushError::Crypto)?;

    let ephemeral =
        EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| WebPushError::Crypto)?;
    let as_public_bytes = ephemeral
        .compute_public_key()
        .map_err(|_| WebPushError::Crypto)?;
    let mut as_public = [0u8; PUSH_P256DH_BYTES];
    if as_public_bytes.as_ref().len() != PUSH_P256DH_BYTES {
        return Err(WebPushError::Crypto);
    }
    as_public.copy_from_slice(as_public_bytes.as_ref());

    let ecdh_secret = agree_ephemeral(
        ephemeral,
        &UnparsedPublicKey::new(&ECDH_P256, ua_public),
        |shared| {
            let mut out = Zeroizing::new([0u8; 32]);
            if shared.len() != 32 {
                return Err(WebPushError::Crypto);
            }
            out.copy_from_slice(shared);
            Ok(out)
        },
    )
    .map_err(|_| WebPushError::InvalidKeys)??;

    encrypt_with_inputs(
        plaintext,
        ua_public,
        &as_public,
        &ecdh_secret,
        auth_secret,
        &salt,
    )
}

/// Deterministic RFC 8291 + RFC 8188 `aes128gcm` encryption from precomputed ECDH + salt inputs.
pub fn encrypt_with_inputs(
    plaintext: &[u8],
    ua_public: &[u8; PUSH_P256DH_BYTES],
    as_public: &[u8; PUSH_P256DH_BYTES],
    ecdh_secret: &[u8; 32],
    auth_secret: &[u8; PUSH_AUTH_BYTES],
    salt: &[u8; 16],
) -> Result<Vec<u8>, WebPushError> {
    if plaintext.len() > MAX_PUSH_PAYLOAD_BYTES {
        return Err(WebPushError::PayloadTooLarge);
    }
    if ua_public[0] != 0x04 || as_public[0] != 0x04 {
        return Err(WebPushError::InvalidKeys);
    }

    // RFC 8291 section 3.3: IKM = HKDF(auth_secret, ecdh_secret, "WebPush: info\0" || ua || as, 32).
    let prk_key = Salt::new(HKDF_SHA256, auth_secret).extract(ecdh_secret);
    let key_info = [
        b"WebPush: info\0".as_slice(),
        ua_public.as_slice(),
        as_public.as_slice(),
    ];
    let mut ikm = Zeroizing::new([0u8; 32]);
    prk_key
        .expand(&key_info, KeyLen(32))
        .and_then(|okm| okm.fill(&mut *ikm))
        .map_err(|_| WebPushError::Crypto)?;

    // RFC 8291 section 3.4: CEK (16 bytes) and NONCE (12 bytes) from HKDF(salt, IKM).
    let prk = Salt::new(HKDF_SHA256, salt).extract(ikm.as_slice());
    let mut cek = Zeroizing::new([0u8; 16]);
    prk.expand(&[b"Content-Encoding: aes128gcm\0".as_slice()], KeyLen(16))
        .and_then(|okm| okm.fill(&mut *cek))
        .map_err(|_| WebPushError::Crypto)?;
    let mut nonce = Zeroizing::new([0u8; 12]);
    prk.expand(&[b"Content-Encoding: nonce\0".as_slice()], KeyLen(12))
        .and_then(|okm| okm.fill(&mut *nonce))
        .map_err(|_| WebPushError::Crypto)?;

    let mut record = Vec::with_capacity(plaintext.len() + 1 + AES_128_GCM.tag_len());
    record.extend_from_slice(plaintext);
    record.push(0x02);

    let unbound =
        UnboundKey::new(&AES_128_GCM, cek.as_slice()).map_err(|_| WebPushError::Crypto)?;
    let key = LessSafeKey::new(unbound);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(*nonce),
        Aad::empty(),
        &mut record,
    )
    .map_err(|_| WebPushError::Crypto)?;

    let mut body = Vec::with_capacity(CONTENT_CODING_HEADER_LEN + record.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(u8::try_from(PUSH_P256DH_BYTES).map_err(|_| WebPushError::Crypto)?);
    body.extend_from_slice(as_public);
    body.extend_from_slice(&record);
    Ok(body)
}

/// Full lowercase hex SHA-256 hash of a push endpoint URL.
pub fn endpoint_hash_hex(endpoint: &str) -> String {
    let sum = digest(&SHA256, endpoint.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in sum.as_ref() {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Non-secret 16-hex-char fingerprint prefix derived from `SHA-256(endpoint)`.
pub fn endpoint_fingerprint(endpoint_hash: &str) -> String {
    endpoint_hash.chars().take(16).collect()
}
