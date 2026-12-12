use super::{ApiToken, EnrollmentToken, TokenHash, is_token_match, token_hash};

#[test]
fn tokens_are_redacted_and_verified_without_storing_plaintext() {
    let token = EnrollmentToken::mint().unwrap();
    let other = EnrollmentToken::mint().unwrap();
    let hash = token_hash(token.expose_secret()).unwrap();
    assert!(is_token_match(token.expose_secret(), &hash));
    assert!(!is_token_match(other.expose_secret(), &hash));
    assert!(!is_token_match("malformed", &hash));
    assert!(!format!("{token:?}").contains(token.expose_secret()));
    assert!(!format!("{hash:?}").contains(&hash.to_hex()));
    let restored = TokenHash::from_bytes(hash.as_bytes()).unwrap();
    assert!(is_token_match(token.expose_secret(), &restored));
    assert!(TokenHash::from_bytes(&[0; 31]).is_err());
}

#[test]
fn token_purposes_and_noncanonical_encodings_are_rejected() {
    let api = ApiToken::mint().unwrap();
    assert!(EnrollmentToken::parse(api.expose_secret().to_owned()).is_err());
    let registration = EnrollmentToken::mint().unwrap();
    assert!(ApiToken::parse(registration.expose_secret().to_owned()).is_err());
    assert!(EnrollmentToken::parse(format!("{}=", registration.expose_secret())).is_err());
    assert!(EnrollmentToken::parse(format!("ghreg_{}", "!".repeat(43))).is_err());
    assert!(ApiToken::parse(api.expose_secret().to_owned()).is_ok());
}
