use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use axum::{
    Router,
    body::to_bytes,
    extract::Request,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use deployer::{Backend, Bootstrap, DeployError};
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};
use tokio::sync::Mutex;
use url::Url;
use uuid::Uuid;

use crate::{
    AwsEc2DeployConfig, AwsEc2Deployer,
    credentials::{AwsCredentials, load_credentials, parse_credentials},
    sigv4::{EC2_SERVICE, SignParams, host_header_value, sign_request},
    xml::{
        XmlError, parse_describe_instances, parse_error_code, parse_run_instances,
        parse_terminate_instances,
    },
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

fn aws_test_timestamp() -> OffsetDateTime {
    let date = Date::from_calendar_date(2015, Month::August, 30).unwrap();
    let time = Time::from_hms(12, 36, 0).unwrap();
    PrimitiveDateTime::new(date, time).assume_utc()
}

fn write_private_file(path: &Path, content: &str) {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&tmp, path).unwrap();
}

fn sample_bootstrap() -> Bootstrap {
    Bootstrap {
        endpoint: "https://gateway.example:8443".to_owned(),
        server_ca: "-----BEGIN CERTIFICATE-----\nTESTCA\n-----END CERTIFICATE-----\n".to_owned(),
        token: "single-use-enrollment-token-0123456789abcdef".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"docker\"\n".to_owned(),
    }
}

fn base_config(endpoint: Url, ca_file: PathBuf, credentials_file: PathBuf) -> AwsEc2DeployConfig {
    AwsEc2DeployConfig {
        region: "us-east-1".to_owned(),
        owner_id: "gatehouse-prod".to_owned(),
        endpoint: Some(endpoint),
        ca_file: Some(ca_file),
        credentials_file,
        ami_id: "ami-0123456789abcdef0".to_owned(),
        instance_type: "t3.small".to_owned(),
        allowed_instance_types: vec!["t3.small".to_owned(), "c7g.medium".to_owned()],
        subnet_id: "subnet-0123456789abcdef0".to_owned(),
        security_group_ids: vec!["sg-0123456789abcdef0".to_owned()],
        iam_instance_profile: None,
        key_name: None,
        root_volume_gib: 24,
        root_device_name: Some("/dev/xvda".to_owned()),
        max_hourly_guard: Some(20),
        max_lifetime_seconds: Some(3_600),
        extra_tags: BTreeMap::from([("env".to_owned(), "dev".to_owned())]),
    }
}

struct MockTlsBundle {
    ca_pem: String,
    acceptor: tokio_rustls::TlsAcceptor,
}

fn generate_mock_tls(common_name: &str) -> MockTlsBundle {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.distinguished_name = rcgen::DistinguishedName::new();
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    ca_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    ca_params.not_after = rcgen::date_time_ymd(2035, 1, 1);
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();

    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned(), "localhost".to_owned()])
            .unwrap();
    leaf_params.distinguished_name = rcgen::DistinguishedName::new();
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "127.0.0.1");
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    leaf_params.not_after = rcgen::date_time_ymd(2035, 1, 1);
    let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();

    let cert_chain = vec![leaf.der().clone(), ca.der().clone()];
    let key_der = rustls_pemfile::private_key(&mut leaf_key.serialize_pem().as_bytes())
        .unwrap()
        .unwrap();
    let tls_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key_der)
        .unwrap();
    MockTlsBundle {
        ca_pem: ca.pem(),
        acceptor: tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg)),
    }
}

struct MockHttpsServer {
    endpoint: Url,
    ca_pem: String,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for MockHttpsServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn start_https_mock<F, Fut>(handler: F) -> MockHttpsServer
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response> + Send + 'static,
{
    let tls = generate_mock_tls("mochiba-aws-mock-ca");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let app = Router::new().route("/", post(handler));
    let acceptor = tls.acceptor;

    let handle = tokio::spawn(async move {
        let builder =
            hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let app = app.clone();
            let builder = builder.clone();
            tokio::spawn(async move {
                if let Ok(tls_stream) = acceptor.accept(stream).await {
                    let io = hyper_util::rt::TokioIo::new(tls_stream);
                    let service = hyper_util::service::TowerToHyperService::new(app);
                    let _ = builder.serve_connection(io, service).await;
                }
            });
        }
    });

    MockHttpsServer {
        endpoint: Url::parse(&format!("https://127.0.0.1:{}/", addr.port())).unwrap(),
        ca_pem: tls.ca_pem,
        handle,
    }
}

fn parse_form_body(body: &str) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn parse_amz_date(raw: &str) -> OffsetDateTime {
    let year: i32 = raw[0..4].parse().unwrap();
    let month_num: u8 = raw[4..6].parse().unwrap();
    let day: u8 = raw[6..8].parse().unwrap();
    let hour: u8 = raw[9..11].parse().unwrap();
    let minute: u8 = raw[11..13].parse().unwrap();
    let second: u8 = raw[13..15].parse().unwrap();
    let date = Date::from_calendar_date(year, Month::try_from(month_num).unwrap(), day).unwrap();
    let time = Time::from_hms(hour, minute, second).unwrap();
    PrimitiveDateTime::new(date, time).assume_utc()
}

fn verify_sigv4_request(
    req_headers: &axum::http::HeaderMap,
    body: &[u8],
    endpoint_host: &str,
    region: &str,
    creds: &AwsCredentials,
) {
    let amz_date = req_headers
        .get("x-amz-date")
        .and_then(|v| v.to_str().ok())
        .expect("x-amz-date header");
    let content_type = req_headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .expect("content-type header");
    let actual_auth = req_headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .expect("authorization header");
    let actual_token = req_headers
        .get("x-amz-security-token")
        .and_then(|v| v.to_str().ok());
    assert_eq!(actual_token, creds.session_token());

    let expected = sign_request(
        &SignParams {
            method: "POST",
            uri_path: "/",
            query: &[],
            headers: &[
                ("content-type".to_owned(), content_type.to_owned()),
                ("host".to_owned(), endpoint_host.to_owned()),
            ],
            payload: body,
            region,
            service: EC2_SERVICE,
            now: parse_amz_date(amz_date),
        },
        creds,
    );
    assert_eq!(actual_auth, expected.authorization.as_str());
}

#[test]
fn sigv4_matches_official_aws_test_vectors() {
    let creds = AwsCredentials::from_parts(
        "AKIDEXAMPLE",
        "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        None,
    )
    .unwrap();

    // AWS SigV4 official vector: get-vanilla
    let vanilla = sign_request(
        &SignParams {
            method: "GET",
            uri_path: "/",
            query: &[],
            headers: &[("Host".to_owned(), "example.amazonaws.com".to_owned())],
            payload: b"",
            region: "us-east-1",
            service: "service",
            now: aws_test_timestamp(),
        },
        &creds,
    );
    assert_eq!(
        vanilla.signature,
        "5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
    );
    assert_eq!(
        vanilla.authorization.as_str(),
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
    );

    // AWS SigV4 official vector: get-vanilla-query-order-key-case
    let sorted_query = sign_request(
        &SignParams {
            method: "GET",
            uri_path: "/",
            query: &[
                ("Param2".to_owned(), "value2".to_owned()),
                ("Param1".to_owned(), "value1".to_owned()),
            ],
            headers: &[("Host".to_owned(), "example.amazonaws.com".to_owned())],
            payload: b"",
            region: "us-east-1",
            service: "service",
            now: aws_test_timestamp(),
        },
        &creds,
    );
    assert!(
        sorted_query
            .canonical_request
            .contains("Param1=value1&Param2=value2")
    );
    assert_eq!(
        sorted_query.signature,
        "b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"
    );

    // Header trimming, whitespace collapsing, and duplicate merging.
    let merged = sign_request(
        &SignParams {
            method: "GET",
            uri_path: "/",
            query: &[],
            headers: &[
                ("Host".to_owned(), "example.amazonaws.com".to_owned()),
                ("My-Header".to_owned(), "  a   b  ".to_owned()),
                ("my-header".to_owned(), "\tc\td".to_owned()),
            ],
            payload: b"",
            region: "us-east-1",
            service: "service",
            now: aws_test_timestamp(),
        },
        &creds,
    );
    assert!(merged.canonical_request.contains("my-header:a b,c d\n"));
}

#[test]
fn sigv4_signs_ec2_post_with_sts_token_and_redacts_debug() {
    let sts = AwsCredentials::from_parts(
        "ASIAEXAMPLE",
        "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
        Some("FwoGZXIvYXdzEBYaDTestToken".to_owned()),
    )
    .unwrap();
    let custom_url = Url::parse("https://127.0.0.1:18443/").unwrap();
    let host = host_header_value(&custom_url).unwrap();
    assert_eq!(host, "127.0.0.1:18443");
    assert_eq!(
        host_header_value(&Url::parse("https://ec2.us-east-1.amazonaws.com/").unwrap()).unwrap(),
        "ec2.us-east-1.amazonaws.com"
    );
    let ec2_signed = sign_request(
        &SignParams {
            method: "POST",
            uri_path: "/",
            query: &[],
            headers: &[
                (
                    "content-type".to_owned(),
                    "application/x-www-form-urlencoded; charset=utf-8".to_owned(),
                ),
                ("host".to_owned(), host),
            ],
            payload: b"Action=DescribeInstances&Version=2016-11-15",
            region: "us-east-1",
            service: EC2_SERVICE,
            now: aws_test_timestamp(),
        },
        &sts,
    );
    assert!(
        ec2_signed
            .authorization
            .contains("SignedHeaders=content-type;host;x-amz-date;x-amz-security-token")
    );
    assert_eq!(
        ec2_signed.security_token.as_deref().map(String::as_str),
        Some("FwoGZXIvYXdzEBYaDTestToken")
    );
    let debug = format!("{ec2_signed:?}");
    assert!(!debug.contains("ASIAEXAMPLE"));
    assert!(!debug.contains("FwoGZXIvYXdzEBYaDTestToken"));
}

#[tokio::test]
async fn credentials_parser_redaction_and_private_file_enforcement() {
    let snake = parse_credentials(
        r#"{"access_key_id":"AKIA1","secret_access_key":"SECRET1","session_token":"TOK1"}"#,
    )
    .unwrap();
    assert_eq!(snake.access_key_id(), "AKIA1");
    assert_eq!(snake.secret_access_key(), "SECRET1");
    assert_eq!(snake.session_token(), Some("TOK1"));
    let dbg = format!("{snake:?}");
    assert!(!dbg.contains("AKIA1"));
    assert!(!dbg.contains("SECRET1"));
    assert!(!dbg.contains("TOK1"));

    let pascal = parse_credentials(
        r#"{"Version":1,"AccessKeyId":"AKIA2","SecretAccessKey":"SECRET2","Expiration":"2030-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    assert_eq!(pascal.access_key_id(), "AKIA2");
    assert_eq!(pascal.session_token(), None);

    let env = parse_credentials(
        "# AWS credentials\nexport AWS_ACCESS_KEY_ID=\"AKIA3\"\nAWS_SECRET_ACCESS_KEY='SECRET3'\naws_session_token=\"\"\n",
    )
    .unwrap();
    assert_eq!(env.access_key_id(), "AKIA3");
    assert_eq!(env.secret_access_key(), "SECRET3");
    assert_eq!(env.session_token(), None);

    let dir = TempDir::new().unwrap();
    let creds_path = dir.path().join("creds.env");
    fs::write(
        &creds_path,
        "AWS_ACCESS_KEY_ID=AKIA4\nAWS_SECRET_ACCESS_KEY=SECRET4\n",
    )
    .unwrap();

    #[cfg(unix)]
    {
        fs::set_permissions(&creds_path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            load_credentials(&creds_path).await,
            Err(DeployError::Invalid)
        ));

        fs::set_permissions(&creds_path, fs::Permissions::from_mode(0o600)).unwrap();
        let loaded = load_credentials(&creds_path).await.unwrap();
        assert_eq!(loaded.access_key_id(), "AKIA4");

        let link_path = dir.path().join("creds-link.env");
        std::os::unix::fs::symlink(&creds_path, &link_path).unwrap();
        assert!(matches!(
            load_credentials(&link_path).await,
            Err(DeployError::Invalid)
        ));
    }
}

#[test]
fn xml_parser_handles_ec2_responses_ignores_nested_decoys_and_rejects_unsafe_xml() {
    let run_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<RunInstancesResponse xmlns="http://ec2.amazonaws.com/doc/2016-11-15/">
  <instancesSet><item><instanceId>i-0123456789abcdef0</instanceId></item></instancesSet>
</RunInstancesResponse>"#;
    assert_eq!(
        parse_run_instances(run_xml).unwrap(),
        vec!["i-0123456789abcdef0"]
    );
    assert!(matches!(
        parse_run_instances("<RunInstancesResponse><instancesSet/></RunInstancesResponse>"),
        Err(XmlError::Malformed)
    ));
    assert!(matches!(
        parse_run_instances(
            "<RunInstancesResponse><instancesSet><item><instanceId/></item></instancesSet></RunInstancesResponse>"
        ),
        Err(XmlError::Malformed)
    ));

    let describe_xml = r"<DescribeInstancesResponse>
  <reservationSet>
    <item>
      <instancesSet>
        <item>
          <instanceId>i-0abc1234</instanceId>
          <instanceState><code>16</code><name>running</name></instanceState>
          <networkInterfaceSet>
            <item>
              <tagSet>
                <item><key>mochiba:lease</key><value>decoy-lease</value></item>
                <item><key>mochiba:managed-by</key><value>decoy</value></item>
              </tagSet>
            </item>
          </networkInterfaceSet>
          <groupSet><item><groupName>decoy-group</groupName><name>terminated</name></item></groupSet>
          <tagSet>
            <item><key>mochiba:lease</key><value>01960000-0000-7000-8000-000000000001</value></item>
            <item><key>mochiba:managed-by</key><value>gatehouse</value></item>
            <item><key>note</key><value>a &amp; b &lt; c &#x41;&#66;</value></item>
          </tagSet>
        </item>
      </instancesSet>
    </item>
  </reservationSet>
  <nextToken>tok-2</nextToken>
</DescribeInstancesResponse>";
    let page = parse_describe_instances(describe_xml).unwrap();
    assert_eq!(page.next_token.as_deref(), Some("tok-2"));
    assert_eq!(page.instances.len(), 1);
    assert_eq!(page.instances[0].instance_id, "i-0abc1234");
    assert_eq!(page.instances[0].state, "running");
    assert_eq!(
        page.instances[0]
            .tags
            .get("mochiba:lease")
            .map(String::as_str),
        Some("01960000-0000-7000-8000-000000000001")
    );
    assert_eq!(
        page.instances[0].tags.get("note").map(String::as_str),
        Some("a & b < c AB")
    );

    let term_xml = "<TerminateInstancesResponse><instancesSet><item><instanceId>i-0abc1234</instanceId></item></instancesSet></TerminateInstancesResponse>";
    assert_eq!(
        parse_terminate_instances(term_xml).unwrap(),
        vec!["i-0abc1234"]
    );

    let err_xml = "<Response><Errors><Error><Code>IdempotentParameterMismatch</Code><Message>bad</Message></Error></Errors></Response>";
    assert_eq!(
        parse_error_code(err_xml).as_deref(),
        Some("IdempotentParameterMismatch")
    );

    assert_eq!(
        parse_describe_instances("<!DOCTYPE foo><DescribeInstancesResponse/>"),
        Err(XmlError::ForbiddenDoctype)
    );
    assert_eq!(
        parse_describe_instances(
            "<DescribeInstancesResponse><unclosed></DescribeInstancesResponse>"
        ),
        Err(XmlError::Malformed)
    );

    let mut deep_xml = String::new();
    for i in 0..35 {
        write!(deep_xml, "<a{i}>").unwrap();
    }
    for i in (0..35).rev() {
        write!(deep_xml, "</a{i}>").unwrap();
    }
    assert_eq!(
        parse_describe_instances(&deep_xml),
        Err(XmlError::DepthExceeded)
    );
    assert_eq!(
        parse_describe_instances("<DescribeInstancesResponse/><DescribeInstancesResponse/>"),
        Err(XmlError::Malformed)
    );
    for bad_tag in ["<foo:/>", "<:bar/>", "<a:b:c/>", "<!😀😀😀><a/>"] {
        assert_eq!(parse_describe_instances(bad_tag), Err(XmlError::Malformed));
    }
}

#[test]
fn config_validation_enforces_guardrails_and_bounds() {
    let base = base_config(
        Url::parse("https://ec2.us-east-1.amazonaws.com/").unwrap(),
        PathBuf::from("/etc/gatehouse/ca.pem"),
        PathBuf::from("/etc/gatehouse/aws-creds.json"),
    );
    base.validate().unwrap();

    let mut bad = base.clone();
    bad.allowed_instance_types.clear();
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.instance_type = "p4d.24xlarge".to_owned();
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    for region in ["us", "US-EAST-1", "us-east-1/foo", "us-east-"] {
        let mut cfg = base.clone();
        cfg.region = region.to_owned();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for owner in [
        "",
        "-bad",
        "bad-",
        "has space",
        "wild*card",
        &"o".repeat(65),
    ] {
        let mut cfg = base.clone();
        cfg.owner_id = owner.to_owned();
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for url in [
        "http://ec2.us-east-1.amazonaws.com/",
        "https://ec2.us-east-1.amazonaws.com/v1",
        "https://ec2.us-east-1.amazonaws.com/?a=1",
        "https://ec2.us-east-1.amazonaws.com/#frag",
        "https://user:pass@ec2.us-east-1.amazonaws.com/",
    ] {
        let mut cfg = base.clone();
        cfg.endpoint = Some(Url::parse(url).unwrap());
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    let mut bad = base.clone();
    bad.ami_id = "ami-INVALID".to_owned();
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.subnet_id = "sub-01234567".to_owned();
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    // Duplicate and >16 security groups rejected.
    let mut bad = base.clone();
    bad.security_group_ids = vec!["sg-01234567".to_owned(), "sg-01234567".to_owned()];
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.security_group_ids = (0..17).map(|i| format!("sg-{i:08x}")).collect();
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    for gib in [7, 513] {
        let mut cfg = base.clone();
        cfg.root_volume_gib = gib;
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for guard in [0, 501] {
        let mut cfg = base.clone();
        cfg.max_hourly_guard = Some(guard);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    for ttl in [59, 86_401] {
        let mut cfg = base.clone();
        cfg.max_lifetime_seconds = Some(ttl);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }

    let mut bad = base.clone();
    bad.credentials_file = PathBuf::from("relative/creds.json");
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.ca_file = Some(PathBuf::from("/etc/gatehouse/../ca.pem"));
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));
}

#[test]
fn config_validation_enforces_extra_tags_bounds() {
    let base = base_config(
        Url::parse("https://ec2.us-east-1.amazonaws.com/").unwrap(),
        PathBuf::from("/etc/gatehouse/ca.pem"),
        PathBuf::from("/etc/gatehouse/aws-creds.json"),
    );

    // 47 extra tags rejected; 46 accepted (4 managed + 46 extra = 50 AWS tag limit).
    let mut ok_tags = base.clone();
    ok_tags.extra_tags = (0..46)
        .map(|i| (format!("k{i}"), format!("v{i}")))
        .collect();
    ok_tags.validate().unwrap();
    ok_tags
        .extra_tags
        .insert("k46".to_owned(), "v46".to_owned());
    assert!(matches!(ok_tags.validate(), Err(DeployError::Invalid)));

    // Oversized key/value, control char, and reserved keys rejected.
    let mut bad = base.clone();
    bad.extra_tags = BTreeMap::from([("k".repeat(129), "v".to_owned())]);
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.extra_tags = BTreeMap::from([("k".to_owned(), "v".repeat(257))]);
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    let mut bad = base.clone();
    bad.extra_tags = BTreeMap::from([("k".to_owned(), "bad\nval".to_owned())]);
    assert!(matches!(bad.validate(), Err(DeployError::Invalid)));

    for reserved in [
        "Name",
        "name",
        "mochiba:lease",
        "MOCHIBA:custom",
        "aws:tag",
        "AWS:stack",
    ] {
        let mut cfg = base.clone();
        cfg.extra_tags = BTreeMap::from([(reserved.to_owned(), "v".to_owned())]);
        assert!(matches!(cfg.validate(), Err(DeployError::Invalid)));
    }
}

#[tokio::test]
async fn tls_ca_pinning_rejects_untrusted_ca_and_empty_ca_bundle() {
    let server = start_https_mock(|_| async {
        (
            StatusCode::OK,
            "<DescribeInstancesResponse><reservationSet/></DescribeInstancesResponse>",
        )
            .into_response()
    })
    .await;

    let dir = TempDir::new().unwrap();
    let creds_path = dir.path().join("creds.json");
    write_private_file(
        &creds_path,
        r#"{"access_key_id":"AKIATEST","secret_access_key":"SECRETTEST"}"#,
    );

    // Different CA than server's CA -> TLS verification must fail.
    let other_ca = generate_mock_tls("untrusted-other-ca");
    let wrong_ca_path = dir.path().join("wrong-ca.pem");
    fs::write(&wrong_ca_path, other_ca.ca_pem).unwrap();

    let wrong_deployer = AwsEc2Deployer::new(base_config(
        server.endpoint.clone(),
        wrong_ca_path,
        creds_path.clone(),
    ))
    .unwrap();
    assert!(matches!(
        wrong_deployer.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    // Empty / non-PEM CA bundle rejected as Invalid.
    let empty_ca_path = dir.path().join("empty-ca.pem");
    fs::write(&empty_ca_path, "# no certs here\n").unwrap();
    let empty_deployer = AwsEc2Deployer::new(base_config(
        server.endpoint.clone(),
        empty_ca_path,
        creds_path.clone(),
    ))
    .unwrap();
    assert!(matches!(
        empty_deployer.list_managed().await,
        Err(DeployError::Invalid)
    ));

    // Directory path as ca_file rejected by fstat regular-file check.
    let dir_ca_deployer = AwsEc2Deployer::new(base_config(
        server.endpoint.clone(),
        dir.path().to_path_buf(),
        creds_path,
    ))
    .unwrap();
    assert!(matches!(
        dir_ca_deployer.list_managed().await,
        Err(DeployError::Invalid)
    ));
}

fn assert_run_instances_form(
    form: &BTreeMap<String, String>,
    lease_1: Uuid,
    bootstrap: &Bootstrap,
) {
    let expected = [
        ("Action", "RunInstances"),
        ("Version", "2016-11-15"),
        ("MinCount", "1"),
        ("MaxCount", "1"),
        ("InstanceInitiatedShutdownBehavior", "terminate"),
        ("MetadataOptions.HttpEndpoint", "enabled"),
        ("MetadataOptions.HttpTokens", "required"),
        ("MetadataOptions.HttpPutResponseHopLimit", "1"),
        ("BlockDeviceMapping.1.Ebs.VolumeSize", "24"),
        ("BlockDeviceMapping.1.Ebs.VolumeType", "gp3"),
        ("BlockDeviceMapping.1.Ebs.DeleteOnTermination", "true"),
        ("BlockDeviceMapping.1.Ebs.Encrypted", "true"),
        ("IamInstanceProfile.Name", "worker-profile"),
        ("KeyName", "ops-breakglass"),
        ("TagSpecification.1.ResourceType", "instance"),
        ("TagSpecification.1.Tag.1.Key", "mochiba:lease"),
        ("TagSpecification.1.Tag.2.Value", "gatehouse"),
        ("TagSpecification.1.Tag.3.Key", "mochiba:owner"),
        ("TagSpecification.1.Tag.3.Value", "gatehouse-prod"),
        ("TagSpecification.1.Tag.5.Key", "env"),
        ("TagSpecification.1.Tag.6.Key", "team"),
    ];
    for (key, value) in expected {
        assert_eq!(form.get(key).map(String::as_str), Some(value), "key={key}");
    }
    assert_eq!(
        form.get("ClientToken").map(String::as_str),
        Some(lease_1.to_string().as_str())
    );
    assert_eq!(
        form.get("TagSpecification.1.Tag.4.Value")
            .map(String::as_str),
        Some(format!("mochiba-{lease_1}").as_str())
    );
    let decoded_ud = String::from_utf8(
        STANDARD
            .decode(form.get("UserData").unwrap().as_bytes())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(decoded_ud, bootstrap.cloud_config(lease_1).unwrap());
    assert!(!decoded_ud.contains("BEGIN PRIVATE KEY"));
}

#[tokio::test]
async fn provision_verifies_sigv4_params_errors_and_hourly_guard() {
    let creds = AwsCredentials::from_parts("AKIAPROV", "SECRETPROVKEY", None).unwrap();
    let captured: Arc<Mutex<Vec<BTreeMap<String, String>>>> = Arc::new(Mutex::new(Vec::new()));
    let mode = Arc::new(Mutex::new("ok".to_owned()));
    let calls = Arc::new(AtomicUsize::new(0));
    let expected_host: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

    let (captured_srv, mode_srv, calls_srv, host_srv) = (
        captured.clone(),
        mode.clone(),
        calls.clone(),
        expected_host.clone(),
    );
    let server = start_https_mock(move |req: Request| {
        let (captured, mode, calls, host_srv) = (
            captured_srv.clone(),
            mode_srv.clone(),
            calls_srv.clone(),
            host_srv.clone(),
        );
        let creds = AwsCredentials::from_parts("AKIAPROV", "SECRETPROVKEY", None).unwrap();
        async move {
            calls.fetch_add(1, Ordering::SeqCst);
            let headers = req.headers().clone();
            let body = to_bytes(req.into_body(), 1_048_576).await.unwrap();
            let host = host_srv.lock().await.clone();
            verify_sigv4_request(&headers, &body, &host, "us-east-1", &creds);
            captured
                .lock()
                .await
                .push(parse_form_body(std::str::from_utf8(&body).unwrap()));
            match mode.lock().await.as_str() {
                "conflict" => (
                    StatusCode::BAD_REQUEST,
                    "<Response><Errors><Error><Code>IdempotentParameterMismatch</Code></Error></Errors></Response>",
                )
                    .into_response(),
                "empty_id" => (
                    StatusCode::OK,
                    "<RunInstancesResponse><instancesSet><item><instanceId/></item></instancesSet></RunInstancesResponse>",
                )
                    .into_response(),
                _ => (
                    StatusCode::OK,
                    "<RunInstancesResponse><instancesSet><item><instanceId>i-0123456789abcdef0</instanceId></item></instancesSet></RunInstancesResponse>",
                )
                    .into_response(),
            }
        }
    })
    .await;
    *expected_host.lock().await = host_header_value(&server.endpoint).unwrap();

    let dir = TempDir::new().unwrap();
    let ca_path = dir.path().join("ca.pem");
    fs::write(&ca_path, &server.ca_pem).unwrap();
    let creds_path = dir.path().join("creds.json");

    let mut cfg = base_config(server.endpoint.clone(), ca_path, creds_path.clone());
    cfg.max_hourly_guard = Some(2);
    cfg.iam_instance_profile = Some("worker-profile".to_owned());
    cfg.key_name = Some("ops-breakglass".to_owned());
    cfg.extra_tags
        .insert("team".to_owned(), "platform".to_owned());

    let deployer = AwsEc2Deployer::new(cfg).unwrap();
    let bootstrap = sample_bootstrap();
    let lease_1 = Uuid::now_v7();

    assert!(matches!(
        deployer.provision(lease_1, &bootstrap).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    write_private_file(
        &creds_path,
        &format!(
            r#"{{"access_key_id":"{}","secret_access_key":"{}"}}"#,
            creds.access_key_id(),
            creds.secret_access_key()
        ),
    );
    deployer.provision(lease_1, &bootstrap).await.unwrap();
    deployer.provision(lease_1, &bootstrap).await.unwrap();
    assert_run_instances_form(&captured.lock().await[0], lease_1, &bootstrap);

    *mode.lock().await = "conflict".to_owned();
    assert!(matches!(
        deployer.provision(lease_1, &bootstrap).await,
        Err(DeployError::Conflict)
    ));

    *mode.lock().await = "empty_id".to_owned();
    assert!(matches!(
        deployer.provision(lease_1, &bootstrap).await,
        Err(DeployError::Unavailable)
    ));

    *mode.lock().await = "ok".to_owned();
    deployer
        .provision(Uuid::now_v7(), &bootstrap)
        .await
        .unwrap();
    let calls_before_cap = calls.load(Ordering::SeqCst);
    assert!(matches!(
        deployer.provision(Uuid::now_v7(), &bootstrap).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), calls_before_cap);
}

fn mock_destroy_describe_xml(mode: &str, lease_id: Uuid, page_counter: &AtomicUsize) -> String {
    let name = format!("mochiba-{lease_id}");
    match mode {
        "mismatch" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId>i-0123456789abcdef1</instanceId><subnetId>subnet-0123456789abcdef0</subnetId>\
             <instanceState><name>running</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>other-cluster</value></item>\
             <item><key>Name</key><value>{name}</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        "bad_name" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId>i-0123456789abcdef1</instanceId><subnetId>subnet-0123456789abcdef0</subnetId>\
             <instanceState><name>running</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
             <item><key>Name</key><value>wrong-name</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        "bad_subnet" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId>i-0123456789abcdef1</instanceId><subnetId>subnet-ffffffff</subnetId>\
             <instanceState><name>running</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
             <item><key>Name</key><value>{name}</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        "empty_id" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId/><subnetId>subnet-0123456789abcdef0</subnetId>\
             <instanceState><name>running</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
             <item><key>Name</key><value>{name}</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        "malformed_id" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId>not-an-ec2-id</instanceId><subnetId>subnet-0123456789abcdef0</subnetId>\
             <instanceState><name>running</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
             <item><key>Name</key><value>{name}</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        "dup_token" => "<DescribeInstancesResponse><reservationSet/><nextToken>repeat</nextToken></DescribeInstancesResponse>".to_owned(),
        "too_many_pages" => {
            let n = page_counter.fetch_add(1, Ordering::SeqCst);
            format!(
                "<DescribeInstancesResponse><reservationSet/><nextToken>p-{n}</nextToken></DescribeInstancesResponse>"
            )
        }
        "running" | "shutting-down" | "terminated" => format!(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet><item>\
             <instanceId>i-0123456789abcdef0</instanceId><subnetId>subnet-0123456789abcdef0</subnetId>\
             <instanceState><name>{mode}</name></instanceState>\
             <tagSet><item><key>mochiba:lease</key><value>{lease_id}</value></item>\
             <item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
             <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
             <item><key>Name</key><value>{name}</value></item></tagSet>\
             </item></instancesSet></item></reservationSet></DescribeInstancesResponse>"
        ),
        _ => "<DescribeInstancesResponse><reservationSet/></DescribeInstancesResponse>".to_owned(),
    }
}

#[tokio::test]
async fn destroy_verifies_tags_pagination_and_waits_for_terminated() {
    let lease_id = Uuid::now_v7();
    let scenario = Arc::new(Mutex::new("mismatch".to_owned()));
    let terminate_calls = Arc::new(AtomicUsize::new(0));
    let page_counter = Arc::new(AtomicUsize::new(0));

    let (scenario_srv, terminate_srv, page_srv) = (
        scenario.clone(),
        terminate_calls.clone(),
        page_counter.clone(),
    );
    let server = start_https_mock(move |req: Request| {
        let (scenario, terminate_calls, page_counter) = (
            scenario_srv.clone(),
            terminate_srv.clone(),
            page_srv.clone(),
        );
        async move {
            let body = to_bytes(req.into_body(), 1_048_576).await.unwrap();
            let form = parse_form_body(std::str::from_utf8(&body).unwrap());
            if form.get("Action").map_or("", String::as_str) == "TerminateInstances" {
                terminate_calls.fetch_add(1, Ordering::SeqCst);
                assert_eq!(
                    form.get("InstanceId.1").map(String::as_str),
                    Some("i-0123456789abcdef0")
                );
                return (
                    StatusCode::OK,
                    "<TerminateInstancesResponse><instancesSet><item><instanceId>i-0123456789abcdef0</instanceId></item></instancesSet></TerminateInstancesResponse>",
                )
                    .into_response();
            }
            assert_eq!(
                form.get("Filter.3.Name").map(String::as_str),
                Some("tag:mochiba:owner")
            );
            assert_eq!(
                form.get("Filter.3.Value.1").map(String::as_str),
                Some("gatehouse-prod")
            );
            assert_eq!(
                form.get("Filter.4.Name").map(String::as_str),
                Some("subnet-id")
            );
            assert_eq!(
                form.get("Filter.4.Value.1").map(String::as_str),
                Some("subnet-0123456789abcdef0")
            );
            let mode = scenario.lock().await.clone();
            (
                StatusCode::OK,
                mock_destroy_describe_xml(&mode, lease_id, &page_counter),
            )
                .into_response()
        }
    })
    .await;

    let dir = TempDir::new().unwrap();
    let ca_path = dir.path().join("ca.pem");
    fs::write(&ca_path, &server.ca_pem).unwrap();
    let creds_path = dir.path().join("creds.json");
    write_private_file(
        &creds_path,
        r#"{"access_key_id":"AKIADESTROY","secret_access_key":"SECRETDESTROY"}"#,
    );
    let deployer =
        AwsEc2Deployer::new(base_config(server.endpoint.clone(), ca_path, creds_path)).unwrap();

    for conflict_mode in ["mismatch", "bad_name", "bad_subnet"] {
        *scenario.lock().await = conflict_mode.to_owned();
        assert!(matches!(
            deployer.destroy(lease_id).await,
            Err(DeployError::Conflict)
        ));
        assert_eq!(terminate_calls.load(Ordering::SeqCst), 0);
    }

    for bad_mode in ["empty_id", "malformed_id", "dup_token", "too_many_pages"] {
        *scenario.lock().await = bad_mode.to_owned();
        assert!(matches!(
            deployer.destroy(lease_id).await,
            Err(DeployError::Unavailable)
        ));
        assert_eq!(terminate_calls.load(Ordering::SeqCst), 0);
    }

    *scenario.lock().await = "running".to_owned();
    assert!(matches!(
        deployer.destroy(lease_id).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(terminate_calls.load(Ordering::SeqCst), 1);

    *scenario.lock().await = "shutting-down".to_owned();
    assert!(matches!(
        deployer.destroy(lease_id).await,
        Err(DeployError::Unavailable)
    ));
    assert_eq!(terminate_calls.load(Ordering::SeqCst), 1);

    *scenario.lock().await = "terminated".to_owned();
    deployer.destroy(lease_id).await.unwrap();
    assert_eq!(terminate_calls.load(Ordering::SeqCst), 1);

    *scenario.lock().await = "absent".to_owned();
    deployer.destroy(lease_id).await.unwrap();
}

fn mock_list_managed_xml(
    mode: &str,
    next_token: Option<&str>,
    id_a: Uuid,
    id_b: Uuid,
    page_seq: &AtomicUsize,
) -> String {
    match mode {
        "dup" => "<DescribeInstancesResponse><reservationSet/><nextToken>loop</nextToken></DescribeInstancesResponse>".to_owned(),
        "cap" => {
            let n = page_seq.fetch_add(1, Ordering::SeqCst);
            format!("<DescribeInstancesResponse><reservationSet/><nextToken>c-{n}</nextToken></DescribeInstancesResponse>")
        }
        _ => {
            if let Some(tok) = next_token {
                assert_eq!(tok, "page-2");
                let foreign_id = Uuid::now_v7();
                format!(
                    "<DescribeInstancesResponse><reservationSet><item><instancesSet>\
                     <item><instanceId>i-00000004</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>pending</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
                     <item><key>Name</key><value>mochiba-{id_a}</value></item>\
                     <item><key>mochiba:lease</key><value>{id_a}</value></item></tagSet></item>\
                     <item><instanceId>i-00000005</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>stopped</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
                     <item><key>Name</key><value>mochiba-{id_b}</value></item>\
                     <item><key>mochiba:lease</key><value>{id_b}</value></item></tagSet></item>\
                     <item><instanceId>i-00000006</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>running</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>other-cluster</value></item>\
                     <item><key>Name</key><value>mochiba-{foreign_id}</value></item>\
                     <item><key>mochiba:lease</key><value>{foreign_id}</value></item></tagSet></item>\
                     </instancesSet></item></reservationSet></DescribeInstancesResponse>"
                )
            } else {
                let term_id = Uuid::now_v7();
                let wrong_name_id = Uuid::now_v7();
                format!(
                    "<DescribeInstancesResponse><reservationSet><item><instancesSet>\
                     <item><instanceId>i-00000001</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>running</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
                     <item><key>Name</key><value>mochiba-{id_a}</value></item>\
                     <item><key>mochiba:lease</key><value>{id_a}</value></item></tagSet></item>\
                     <item><instanceId>i-00000002</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>terminated</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
                     <item><key>Name</key><value>mochiba-{term_id}</value></item>\
                     <item><key>mochiba:lease</key><value>{term_id}</value></item></tagSet></item>\
                     <item><instanceId>i-00000003</instanceId><subnetId>subnet-0123456789abcdef0</subnetId><instanceState><name>running</name></instanceState>\
                     <tagSet><item><key>mochiba:managed-by</key><value>gatehouse</value></item>\
                     <item><key>mochiba:owner</key><value>gatehouse-prod</value></item>\
                     <item><key>Name</key><value>wrong-name</value></item>\
                     <item><key>mochiba:lease</key><value>{wrong_name_id}</value></item></tagSet></item>\
                     </instancesSet></item></reservationSet><nextToken>page-2</nextToken></DescribeInstancesResponse>"
                )
            }
        }
    }
}

#[tokio::test]
async fn list_managed_paginates_filters_and_fails_closed() {
    let id_a = Uuid::now_v7();
    let id_b = Uuid::now_v7();
    let mode = Arc::new(Mutex::new("pages".to_owned()));
    let page_seq = Arc::new(AtomicUsize::new(0));

    let mode_srv = mode.clone();
    let seq_srv = page_seq.clone();
    let server = start_https_mock(move |req: Request| {
        let mode = mode_srv.clone();
        let page_seq = seq_srv.clone();
        async move {
            let body = to_bytes(req.into_body(), 1_048_576).await.unwrap();
            let form = parse_form_body(std::str::from_utf8(&body).unwrap());
            assert_eq!(
                form.get("Action").map(String::as_str),
                Some("DescribeInstances")
            );
            assert_eq!(
                form.get("Filter.1.Name").map(String::as_str),
                Some("tag:mochiba:managed-by")
            );
            assert_eq!(
                form.get("Filter.1.Value.1").map(String::as_str),
                Some("gatehouse")
            );
            assert_eq!(
                form.get("Filter.2.Name").map(String::as_str),
                Some("tag:mochiba:owner")
            );
            assert_eq!(
                form.get("Filter.2.Value.1").map(String::as_str),
                Some("gatehouse-prod")
            );
            assert_eq!(
                form.get("Filter.3.Name").map(String::as_str),
                Some("subnet-id")
            );
            assert_eq!(
                form.get("Filter.3.Value.1").map(String::as_str),
                Some("subnet-0123456789abcdef0")
            );
            assert_eq!(
                form.get("Filter.4.Name").map(String::as_str),
                Some("instance-state-name")
            );
            assert_eq!(form.get("MaxResults").map(String::as_str), Some("100"));

            let cur_mode = mode.lock().await.clone();
            let xml = mock_list_managed_xml(
                &cur_mode,
                form.get("NextToken").map(String::as_str),
                id_a,
                id_b,
                &page_seq,
            );
            (StatusCode::OK, xml).into_response()
        }
    })
    .await;

    let dir = TempDir::new().unwrap();
    let ca_path = dir.path().join("ca.pem");
    fs::write(&ca_path, &server.ca_pem).unwrap();
    let creds_path = dir.path().join("creds.json");
    write_private_file(
        &creds_path,
        r#"{"access_key_id":"AKIALIST","secret_access_key":"SECRETLIST"}"#,
    );
    let deployer =
        AwsEc2Deployer::new(base_config(server.endpoint.clone(), ca_path, creds_path)).unwrap();

    let mut found = deployer.list_managed().await.unwrap();
    found.sort();
    let mut expected = vec![id_a, id_b];
    expected.sort();
    assert_eq!(found, expected);

    *mode.lock().await = "dup".to_owned();
    assert!(matches!(
        deployer.list_managed().await,
        Err(DeployError::Unavailable)
    ));

    *mode.lock().await = "cap".to_owned();
    assert!(matches!(
        deployer.list_managed().await,
        Err(DeployError::Unavailable)
    ));
}

#[tokio::test]
async fn credentials_rotation_reloads_sts_keys_on_next_request() {
    let active_creds = Arc::new(Mutex::new(
        AwsCredentials::from_parts("AKIASTATIC1", "SECRETSTATIC1", None).unwrap(),
    ));
    let expected_host: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

    let creds_srv = active_creds.clone();
    let host_srv = expected_host.clone();
    let server = start_https_mock(move |req: Request| {
        let creds_srv = creds_srv.clone();
        let host_srv = host_srv.clone();
        async move {
            let headers = req.headers().clone();
            let body = to_bytes(req.into_body(), 1_048_576).await.unwrap();
            let host = host_srv.lock().await.clone();
            let guard = creds_srv.lock().await;
            verify_sigv4_request(&headers, &body, &host, "us-east-1", &guard);
            (
                StatusCode::OK,
                "<DescribeInstancesResponse><reservationSet/></DescribeInstancesResponse>",
            )
                .into_response()
        }
    })
    .await;
    *expected_host.lock().await = host_header_value(&server.endpoint).unwrap();

    let dir = TempDir::new().unwrap();
    let ca_path = dir.path().join("ca.pem");
    fs::write(&ca_path, &server.ca_pem).unwrap();
    let creds_path = dir.path().join("creds.json");
    write_private_file(
        &creds_path,
        r#"{"access_key_id":"AKIASTATIC1","secret_access_key":"SECRETSTATIC1"}"#,
    );

    let deployer = AwsEc2Deployer::new(base_config(
        server.endpoint.clone(),
        ca_path,
        creds_path.clone(),
    ))
    .unwrap();
    assert_eq!(deployer.list_managed().await.unwrap(), Vec::<Uuid>::new());

    // Atomically rotate to STS temporary credentials and verify next request uses them immediately.
    write_private_file(
        &creds_path,
        r#"{"AccessKeyId":"ASIASTS2","SecretAccessKey":"SECRETSTS2","SessionToken":"STS-SESSION-TOKEN-2"}"#,
    );
    *active_creds.lock().await = AwsCredentials::from_parts(
        "ASIASTS2",
        "SECRETSTS2",
        Some("STS-SESSION-TOKEN-2".to_owned()),
    )
    .unwrap();
    assert_eq!(deployer.list_managed().await.unwrap(), Vec::<Uuid>::new());
}
