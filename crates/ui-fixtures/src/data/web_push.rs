use gatehouse_wire::{
    RequestId, WebPushConfigResponse, WebPushSubscriptionListResponse, WebPushSubscriptionSummary,
    WebPushTestResponse,
};

pub fn web_push_config() -> WebPushConfigResponse {
    WebPushConfigResponse {
        enabled: true,
        vapid_public_key: Some(
            "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"
                .to_owned(),
        ),
    }
}

pub fn web_push_subscriptions(populated: bool) -> WebPushSubscriptionListResponse {
    let subscriptions = if populated {
        let id: RequestId = "01960000-0000-7000-8000-000000000301"
            .parse()
            .expect("static push subscription id");
        vec![WebPushSubscriptionSummary {
            id,
            endpoint_host: "fcm.googleapis.com".to_owned(),
            endpoint_fingerprint: "9a3f1b7c2d0e4f8a".to_owned(),
            label: "Chrome on Linux".to_owned(),
            created_at: 1_760_000_000,
            last_used_at: Some(1_760_001_200),
        }]
    } else {
        Vec::new()
    };
    WebPushSubscriptionListResponse { subscriptions }
}

pub fn web_push_test_response() -> WebPushTestResponse {
    WebPushTestResponse {
        sent: 1,
        failed: 0,
        pruned: 0,
    }
}
