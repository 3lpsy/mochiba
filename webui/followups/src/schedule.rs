use gatehouse_wire::QueuedFollowup;

pub(super) fn timestamp(date: &str) -> Result<u64, &'static str> {
    if date.is_empty() {
        return Ok(0);
    }
    let milliseconds = js_sys::Date::parse(date);
    if !milliseconds.is_finite() || milliseconds < js_sys::Date::now() {
        return Err("Choose a future start time.");
    }
    std::time::Duration::try_from_secs_f64(milliseconds / 1000.)
        .map(|value| value.as_secs())
        .map_err(|_| "Invalid start time.")
}
pub(super) fn description(item: &QueuedFollowup) -> String {
    match item.delivery {
        gatehouse_wire::FollowupDelivery::Dispatched { .. } => {
            return "Sent to the orchestrator. Waiting for confirmation.".into();
        }
        gatehouse_wire::FollowupDelivery::Rejected => {
            return "Orchestrator rejected this message".into();
        }
        gatehouse_wire::FollowupDelivery::Queued => {}
    }
    let when = if item.request.due_at == 0 && item.request.repeat_seconds.is_none() {
        "After the current turn".into()
    } else {
        let milliseconds = std::time::Duration::from_secs(item.next_at).as_secs_f64() * 1000.;
        js_sys::Date::new(&milliseconds.into())
            .to_locale_string("default", &js_sys::Object::new())
            .as_string()
            .unwrap_or_default()
    };
    match item.request.repeat_seconds {
        Some(3600) => format!("{when} · Hourly"),
        Some(86_400) => format!("{when} · Daily"),
        Some(604_800) => format!("{when} · Weekly"),
        Some(n) => format!("{when} · Every {n} seconds"),
        None => when,
    }
}

pub(super) fn removal_labels(item: &QueuedFollowup) -> (&'static str, &'static str) {
    use gatehouse_wire::FollowupDelivery;
    match item.delivery {
        FollowupDelivery::Queued => ("Cancel queued message", "Cancel"),
        FollowupDelivery::Dispatched { .. } if item.request.repeat_seconds.is_some() => {
            ("Stop future repeats", "Stop repeats")
        }
        FollowupDelivery::Dispatched { .. } | FollowupDelivery::Rejected => {
            ("Dismiss delivery", "Dismiss")
        }
    }
}
