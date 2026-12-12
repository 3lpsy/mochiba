#[path = "tests/ca.rs"]
mod ca;

use crate::{
    Config, ExchangeFailure, IdTokenRejection, OidcError, OidcProvider, ProviderFailure, Refusal,
    transport::HttpClient,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openidconnect::{HttpRequest, HttpResponse, http::Response};
use orch_runtime::SecretString;
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const ISSUER: &str = "https://identity.example";
const CLIENT: &str = "gatehouse";

struct FakeIdp {
    signing: Mutex<Ed25519KeyPair>,
    token: Mutex<Option<String>>,
    requests: Mutex<Vec<HttpRequest>>,
}
impl FakeIdp {
    fn new() -> Arc<Self> {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Arc::new(Self {
            signing: Mutex::new(Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap()),
            token: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
        })
    }
    fn respond(&self, request: HttpRequest) -> Result<HttpResponse, OidcError> {
        let path = request.uri().path().to_owned();
        self.requests.lock().unwrap().push(request);
        let body = match path.as_str() {
            "/.well-known/openid-configuration" => metadata(),
            "/keys" => {
                json!({"keys":[{"kty":"OKP","crv":"Ed25519","use":"sig","alg":"EdDSA","kid":"one","x":URL_SAFE_NO_PAD.encode(self.signing.lock().unwrap().public_key().as_ref())}]})
            }
            "/token" => {
                json!({"access_token":"access-value","token_type":"Bearer","id_token":self.token.lock().unwrap().as_ref().unwrap()})
            }
            _ => return Err(OidcError::Invalid("unknown fixture path")),
        };
        Ok(Response::builder()
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).unwrap())
            .unwrap())
    }
    async fn provider(self: &Arc<Self>) -> OidcProvider {
        let mut http = HttpClient::new(None).unwrap();
        let fake = self.clone();
        http.mock = Some(Box::new(move |request| fake.respond(request)));
        OidcProvider::discover_with_client(config(), http)
            .await
            .unwrap()
    }
    fn set_token(&self, claims: &Value) {
        let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","kid":"one"}"#);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
        let unsigned = format!("{header}.{payload}");
        let signature = self.signing.lock().unwrap().sign(unsigned.as_bytes());
        *self.token.lock().unwrap() = Some(format!(
            "{unsigned}.{}",
            URL_SAFE_NO_PAD.encode(signature.as_ref())
        ));
    }
}
fn config() -> Config {
    Config {
        issuer_url: ISSUER.into(),
        client_id: CLIENT.into(),
        client_secret: Some(SecretString::new("private-client-secret")),
        redirect_url: "https://gatehouse.example/auth/oidc/callback".into(),
        ca_file: None,
    }
}
fn metadata() -> Value {
    json!({"issuer":ISSUER,"authorization_endpoint":format!("{ISSUER}/authorize"),
        "token_endpoint":format!("{ISSUER}/token"),"jwks_uri":format!("{ISSUER}/keys"),
        "response_types_supported":["code"],"subject_types_supported":["public"],
        "id_token_signing_alg_values_supported":["EdDSA"]})
}
fn claims(nonce: &str) -> Value {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    json!({"iss":ISSUER,"sub":"stable-subject","aud":CLIENT,"exp":now+300,"iat":now,
        "nonce":nonce,"email":"user@example.com","email_verified":true})
}
fn query(url: &str) -> BTreeMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

#[tokio::test]
async fn signed_identity_requires_pkce_and_returns_only_verified_email() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    let auth = provider.begin().unwrap();
    let params = query(&auth.url);
    assert_eq!(params["state"], auth.state);
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["code_challenge_method"], "S256");
    assert!(params["scope"].split(' ').any(|scope| scope == "openid"));
    assert!(!format!("{auth:?}").contains(&params["nonce"]));
    assert!(!format!("{:?}", config()).contains("private-client-secret"));
    fake.set_token(&claims(&params["nonce"]));
    let identity = provider
        .finish("authorization-code", auth.pending)
        .await
        .unwrap();
    assert_eq!(identity.issuer, ISSUER);
    assert_eq!(identity.subject, "stable-subject");
    assert_eq!(identity.verified_email.as_deref(), Some("user@example.com"));
    {
        let requests = fake.requests.lock().unwrap();
        let token = requests
            .iter()
            .find(|request| request.uri().path() == "/token")
            .unwrap();
        let form: BTreeMap<String, String> = url::form_urlencoded::parse(token.body())
            .into_owned()
            .collect();
        assert_eq!(form["code"], "authorization-code");
        assert_eq!(form["grant_type"], "authorization_code");
        assert_eq!(form["redirect_uri"], config().redirect_url);
        let digest = ring::digest::digest(&ring::digest::SHA256, form["code_verifier"].as_bytes());
        assert_eq!(
            params["code_challenge"],
            URL_SAFE_NO_PAD.encode(digest.as_ref())
        );
        assert!(token.headers().contains_key("authorization"));
    }
    let auth = provider.begin().unwrap();
    let mut payload = claims(&query(&auth.url)["nonce"]);
    payload["email_verified"] = json!(false);
    fake.set_token(&payload);
    assert!(
        provider
            .finish("second-code", auth.pending)
            .await
            .unwrap()
            .verified_email
            .is_none()
    );
}

#[tokio::test]
async fn extra_audiences_need_the_client_and_its_authorized_party() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    for (audience, party, is_accepted) in [
        (json!([CLIENT, "provider-project"]), Some(CLIENT), true),
        (json!([CLIENT, "provider-project"]), None, false),
        (
            json!(["provider-project", "another-client"]),
            Some(CLIENT),
            false,
        ),
    ] {
        let auth = provider.begin().unwrap();
        let mut payload = claims(&query(&auth.url)["nonce"]);
        payload["aud"] = audience.clone();
        if let Some(party) = party {
            payload["azp"] = json!(party);
        }
        fake.set_token(&payload);
        assert_eq!(
            provider.finish("code", auth.pending).await.is_ok(),
            is_accepted,
            "audience {audience} with authorized party {party:?}"
        );
    }
}

#[tokio::test]
async fn signature_nonce_issuer_audience_expiry_and_access_hash_fail_closed() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    for (field, value, reason) in [
        ("nonce", json!("wrong-nonce"), "id_token_rejected"),
        (
            "iss",
            json!("https://different.example"),
            "id_token_rejected",
        ),
        ("aud", json!("another-client"), "id_token_rejected"),
        ("exp", json!(1), "id_token_rejected"),
        ("azp", json!("another-client"), "authorized_party_mismatch"),
        (
            "at_hash",
            json!("incorrect-hash"),
            "access_token_hash_mismatch",
        ),
        ("sub", json!(""), "subject_malformed"),
    ] {
        let auth = provider.begin().unwrap();
        let mut payload = claims(&query(&auth.url)["nonce"]);
        payload[field] = value;
        fake.set_token(&payload);
        let Err(OidcError::Unauthorized(refusal)) = provider.finish("code", auth.pending).await
        else {
            panic!("accepted invalid {field}");
        };
        assert_eq!(refusal.code(), reason, "invalid {field}: {refusal}");
    }
    let auth = provider.begin().unwrap();
    let attacker = FakeIdp::new();
    attacker.set_token(&claims(&query(&auth.url)["nonce"]));
    *fake.token.lock().unwrap() = attacker.token.lock().unwrap().clone();
    assert!(provider.finish("code", auth.pending).await.is_err());
}

#[tokio::test]
async fn pending_flow_is_bound_to_provider_and_expires_without_token_exchange() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    let mut auth = provider.begin().unwrap();
    auth.pending.binding.1 = "other-client".into();
    assert!(provider.finish("code", auth.pending).await.is_err());
    let mut auth = provider.begin().unwrap();
    auth.pending.started -= Duration::from_secs(601);
    assert!(provider.finish("code", auth.pending).await.is_err());
    let auth = provider.begin().unwrap();
    assert!(provider.finish("bad\ncode", auth.pending).await.is_err());
    assert_eq!(fake.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn configuration_discovery_and_transport_reject_unsafe_or_unbounded_inputs() {
    for value in [
        "http://identity.example",
        "https://user:secret@identity.example",
        "https://identity.example/#fragment",
    ] {
        let mut config = config();
        config.issuer_url = value.into();
        assert!(matches!(
            OidcProvider::discover(config).await,
            Err(OidcError::Invalid("issuer URL"))
        ));
    }
    let mut invalid_redirect = config();
    invalid_redirect.redirect_url = "http://gatehouse.example/callback".into();
    assert!(matches!(
        OidcProvider::discover(invalid_redirect).await,
        Err(OidcError::Invalid("redirect URL"))
    ));
    for malicious in [
        json!({"issuer":"https://wrong.example"}),
        json!({"jwks_uri":"http://identity.example/keys"}),
        json!({"token_endpoint":"http://identity.example/token"}),
    ] {
        let mut document = metadata();
        document
            .as_object_mut()
            .unwrap()
            .extend(malicious.as_object().unwrap().clone());
        let fake = FakeIdp::new();
        let mut http = HttpClient::new(None).unwrap();
        http.mock = Some(Box::new(move |request| {
            if request.uri().path().contains("well-known") {
                Ok(Response::builder()
                    .header("content-type", "application/json")
                    .body(serde_json::to_vec(&document).unwrap())
                    .unwrap())
            } else {
                fake.respond(request)
            }
        }));
        assert!(
            OidcProvider::discover_with_client(config(), http)
                .await
                .is_err()
        );
    }
    for (status, body) in [(302, vec![]), (200, vec![b'x'; 1024 * 1024 + 1])] {
        let mut http = HttpClient::new(None).unwrap();
        http.mock = Some(Box::new(move |_| {
            Ok(Response::builder()
                .status(status)
                .body(body.clone())
                .unwrap())
        }));
        assert!(
            http.send(
                openidconnect::http::Request::builder()
                    .uri(ISSUER)
                    .body(vec![])
                    .unwrap()
            )
            .await
            .is_err()
        );
    }
}

#[tokio::test]
async fn exchange_future_can_run_on_the_multithreaded_server_executor() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    let authorization = provider.begin().unwrap();
    fake.set_token(&claims(&query(&authorization.url)["nonce"]));
    let identity =
        tokio::spawn(async move { provider.finish("code", authorization.pending).await })
            .await
            .unwrap()
            .unwrap();
    assert_eq!(identity.subject, "stable-subject");
}

#[tokio::test]
async fn rotation_refreshes_public_keys_without_redeeming_the_code_twice() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    let auth = provider.begin().unwrap();
    let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    *fake.signing.lock().unwrap() = Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
    fake.set_token(&claims(&query(&auth.url)["nonce"]));
    assert_eq!(
        provider
            .finish("single-use-code", auth.pending)
            .await
            .unwrap()
            .subject,
        "stable-subject"
    );
    let requests = fake.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.uri().path() == "/token")
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.uri().path() == "/keys")
            .count(),
        2
    );
}

#[tokio::test]
async fn a_refused_callback_carries_its_reason_and_no_credential() {
    let fake = FakeIdp::new();
    let provider = fake.provider().await;
    let auth = provider.begin().unwrap();
    let nonce = query(&auth.url)["nonce"].clone();
    let mut payload = claims(&nonce);
    payload["aud"] = json!("another-client");
    fake.set_token(&payload);
    let Err(OidcError::Unauthorized(Refusal::IdToken(IdTokenRejection::Audience(detail)))) =
        provider.finish("code", auth.pending).await
    else {
        panic!("a token for another audience was accepted");
    };
    assert!(detail.contains("another-client") && detail.contains(CLIENT));

    let auth = provider.begin().unwrap();
    fake.set_token(&claims("wrong-nonce"));
    let refusal = provider.finish("code", auth.pending).await.unwrap_err();
    assert_eq!(
        refusal,
        OidcError::Unauthorized(Refusal::IdToken(IdTokenRejection::Nonce))
    );
    assert!(!refusal.to_string().contains("wrong-nonce"));

    // The provider's OAuth error reaches the reason; a code it echoes does not.
    let idp = FakeIdp::new();
    let mut http = HttpClient::new(None).unwrap();
    http.mock = Some(Box::new(move |request| {
        if request.uri().path() == "/token" {
            let body = json!({"error":"invalid_grant",
                "error_description":"code one-use-code\nwas already redeemed"});
            Ok(Response::builder()
                .status(400)
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&body).unwrap())
                .unwrap())
        } else {
            idp.respond(request)
        }
    }));
    let provider = OidcProvider::discover_with_client(config(), http)
        .await
        .unwrap();
    let auth = provider.begin().unwrap();
    let refusal = provider
        .finish("one-use-code", auth.pending)
        .await
        .unwrap_err();
    let OidcError::Unauthorized(reason) = &refusal else {
        panic!("a failed exchange was not a refusal: {refusal}");
    };
    assert_eq!(reason.code(), "token_exchange_failed");
    assert_eq!(
        reason,
        &Refusal::TokenExchange(ExchangeFailure::Provider {
            error: "invalid_grant".into(),
            description: Some("code [redacted] was already redeemed".into()),
        })
    );
    let logged = refusal.to_string();
    assert!(!logged.contains("one-use-code") && !logged.contains("private-client-secret"));
}

#[tokio::test]
async fn failed_discovery_names_its_cause() {
    let mut http = HttpClient::new(None).unwrap();
    http.mock = Some(Box::new(|_| {
        Ok(Response::builder().status(503).body(vec![]).unwrap())
    }));
    assert_eq!(
        OidcProvider::discover_with_client(config(), http)
            .await
            .err(),
        Some(OidcError::Unavailable(ProviderFailure::Status(503)))
    );
}
