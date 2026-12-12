use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use mochiba_testkit::fixture;
use tower::ServiceExt;

async fn get_raw(router: axum::Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = router
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

#[tokio::test]
async fn pwa_manifest_service_worker_icons_and_api_no_store_headers() {
    let (_dir, server, _, _) = fixture().await;
    let router = mochiba_router::router(server);

    // Manifest returns valid true-black standalone manifest with no external URLs.
    let (status, headers, body) = get_raw(router.clone(), "/manifest.webmanifest").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "application/manifest+json; charset=utf-8"
    );
    assert!(
        headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("no-cache")
    );
    let manifest_text = String::from_utf8(body).unwrap();
    assert!(!manifest_text.contains("http://"));
    assert!(!manifest_text.contains("https://"));
    let manifest: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["name"], "Gatehouse");
    assert_eq!(manifest["short_name"], "Gatehouse");
    assert_eq!(manifest["display"], "standalone");
    assert_eq!(manifest["background_color"], "#000000");
    assert_eq!(manifest["theme_color"], "#000000");

    // Service worker has proper headers, cache boundaries, and strict click URL regex.
    let (status, headers, body) = get_raw(router.clone(), "/sw.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "application/javascript; charset=utf-8"
    );
    assert!(
        headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("no-cache")
    );
    assert_eq!(
        headers
            .get("service-worker-allowed")
            .unwrap()
            .to_str()
            .unwrap(),
        "/"
    );
    let sw = String::from_utf8(body).unwrap();
    assert!(sw.contains("/api/"));
    assert!(sw.contains("MUTABLE_NETWORK_FIRST"));
    assert!(sw.contains("/webui.js"));
    assert!(sw.contains("/webui_bg.wasm"));
    assert!(sw.contains("/app.css"));
    assert!(sw.contains(r#"cache: "no-cache""#));
    assert!(sw.contains("IMMUTABLE_CACHE_FIRST"));
    assert!(sw.contains(r"/^\/sessions\/[0-9a-fA-F-]+$/"));
    assert!(sw.contains("gatehouse:navigate"));
}

#[tokio::test]
async fn pwa_icons_and_api_no_store_headers() {
    let (_dir, server, _, _) = fixture().await;
    let router = mochiba_router::router(server);

    // Embedded SVG and PNG icons return valid magic bytes and public cache headers.
    let (status, headers, svg) = get_raw(router.clone(), "/icons/icon.svg").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "image/svg+xml; charset=utf-8"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "public, max-age=86400"
    );
    let svg_text = String::from_utf8(svg).unwrap();
    assert!(svg_text.contains("<svg"));
    assert!(
        svg_text.contains("#dc2626") || svg_text.contains("#ef4444"),
        "PWA icon must use Mochiba red branding"
    );

    for icon_path in [
        "/icons/icon-192.png",
        "/icons/icon-512.png",
        "/icons/apple-touch-icon.png",
    ] {
        let (status, headers, png) = get_raw(router.clone(), icon_path).await;
        assert_eq!(status, StatusCode::OK, "icon {icon_path}");
        assert_eq!(
            headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
            "image/png"
        );
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap(),
            "public, max-age=86400"
        );
        assert_eq!(
            &png[..8],
            b"\x89PNG\r\n\x1a\n",
            "valid PNG magic for {icon_path}"
        );
    }

    // Existing API routes retain Cache-Control: no-store.
    for api_route in ["/health", "/api/v1/browser/config"] {
        let (status, headers, _) = get_raw(router.clone(), api_route).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap(),
            "no-store"
        );
    }
}

#[tokio::test]
async fn favicon_ico_and_svg_serve_red_mochiba_icons_without_html_fallback() {
    let (_dir, server, _, _) = fixture().await;
    let public_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        public_dir.path().join("index.html"),
        "<!doctype html><html><body>SPA SHELL</body></html>",
    )
    .unwrap();
    let router = mochiba_router::router_with_public(server, public_dir.path()).unwrap();

    // GET /favicon.ico returns valid binary ICO bytes, not index.html fallback.
    let (status, headers, ico) = get_raw(router.clone(), "/favicon.ico").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "image/x-icon"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "public, max-age=86400"
    );
    assert!(ico.len() > 22, "favicon.ico must contain icon entries");
    assert_eq!(&ico[..4], b"\x00\x00\x01\x00", "valid ICO container header");
    assert!(!ico.starts_with(b"<!doctype"), "must not fall back to HTML");

    // GET /favicon.svg returns Mochiba red SVG, not index.html fallback.
    let (status, headers, svg_bytes) = get_raw(router, "/favicon.svg").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap().to_str().unwrap(),
        "image/svg+xml; charset=utf-8"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "public, max-age=86400"
    );
    let svg = String::from_utf8(svg_bytes).unwrap();
    assert!(svg.contains("<svg"), "must be SVG");
    assert!(!svg.contains("SPA SHELL"), "must not fall back to HTML");
    assert!(
        svg.contains("#dc2626") && svg.contains("#ef4444"),
        "favicon.svg must use Mochiba red palette"
    );
}
