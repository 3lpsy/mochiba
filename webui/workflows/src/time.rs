use wire_workflows::Schedule;

#[cfg(target_arch = "wasm32")]
pub(crate) fn now_unix_secs() -> u64 {
    let ms = js_sys::Date::now();
    if ms.is_finite() && ms > 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            (ms / 1000.0) as u64
        }
    } else {
        0
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn display(value: u64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(
        std::time::Duration::from_secs(value).as_secs_f64() * 1000.0,
    ));
    date.to_locale_string("default", &js_sys::Object::new())
        .into()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn display(value: u64) -> String {
    let (year, month, day, hour, minute, _) =
        wire_workflows::cron::unix_to_civil(i64::try_from(value).unwrap_or(0));
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn input(value: u64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(
        std::time::Duration::from_secs(value).as_secs_f64() * 1000.0,
    ));
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes()
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn input(value: u64) -> String {
    let (year, month, day, hour, minute, _) =
        wire_workflows::cron::unix_to_civil(i64::try_from(value).unwrap_or(0));
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}")
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn parse(value: &str) -> Option<u64> {
    std::time::Duration::try_from_secs_f64(js_sys::Date::parse(value) / 1000.0)
        .ok()
        .map(|v| v.as_secs())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn parse(_value: &str) -> Option<u64> {
    None
}

pub(crate) fn cadence(schedule: Option<&Schedule>) -> String {
    match schedule {
        None => "Manual".into(),
        Some(s) => {
            if let Some(expr) = &s.cron {
                let summary = wire_workflows::cron::CronExpression::parse(expr)
                    .map_or_else(|_| format!("Cron ({expr})"), |c| c.describe());
                return match s.timezone.as_deref().map(str::trim) {
                    Some(tz) if !tz.is_empty() && tz != "UTC" && tz != "Z" => {
                        format!("{summary} ({tz})")
                    }
                    _ => summary,
                };
            }
            match s.interval_seconds {
                None => "Once".into(),
                Some(3600) => "Hourly".into(),
                Some(86_400) => "Daily".into(),
                Some(604_800) => "Weekly".into(),
                Some(n) => format!("Every {n} s"),
            }
        }
    }
}

pub(crate) fn build_schedule(
    timing: &str,
    start: &str,
    interval: &str,
    cron_expr: &str,
    cron_tz: &str,
) -> Result<Option<Schedule>, String> {
    if timing == "manual" {
        return Ok(None);
    }
    if timing == "cron" {
        let expr = cron_expr.trim().to_owned();
        let tz = cron_tz.trim().to_owned();
        crate::cron_fields::evaluate_cron_preview(&expr, &tz, now_unix_secs())?;
        return Ok(Some(Schedule {
            start_at: 0,
            interval_seconds: None,
            cron: Some(expr),
            timezone: (!tz.is_empty()).then_some(tz),
        }));
    }
    let Some(start_at) = parse(start) else {
        return Err("Enter a local date and time.".into());
    };
    let interval_seconds = if timing == "repeat" {
        let Ok(n) = interval.parse::<u32>() else {
            return Err("Enter an interval in seconds.".into());
        };
        Some(n)
    } else {
        None
    };
    Ok(Some(Schedule {
        start_at,
        interval_seconds,
        cron: None,
        timezone: None,
    }))
}
