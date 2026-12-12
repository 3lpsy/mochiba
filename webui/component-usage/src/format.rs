use gatehouse_webui_api::ObservedCounter;
use gatehouse_wire::UsageSource;

pub(super) fn source_name(source: UsageSource) -> &'static str {
    match source {
        UsageSource::Acp => "ACP",
        UsageSource::Claude => "Claude",
        UsageSource::Codex => "Codex",
        UsageSource::OpenCode => "OpenCode",
        UsageSource::Antigravity => "Antigravity",
        UsageSource::Endpoint => "Endpoint",
        UsageSource::Estimator => "Estimator",
    }
}
pub(super) fn count(value: Option<u64>) -> String {
    value.map_or_else(
        || "Unknown".into(),
        |value| {
            let digits = value.to_string();
            let mut formatted = String::new();
            for (index, digit) in digits.chars().enumerate() {
                if index > 0 && (digits.len() - index).is_multiple_of(3) {
                    formatted.push(',');
                }
                formatted.push(digit);
            }
            formatted
        },
    )
}
pub(super) fn observed(counter: &ObservedCounter) -> String {
    let value = count(counter.known);
    if counter.known.is_some() && counter.missing_intervals > 0 {
        format!("{value} observed · partial")
    } else {
        value
    }
}
pub(super) fn money(value: u64) -> String {
    format!("{}.{:06}", value / 1_000_000, value % 1_000_000)
}
pub(super) fn percentage(value: u64) -> String {
    format!("{}.{:02}%", value / 100, value % 100)
}
#[allow(clippy::cast_precision_loss)]
pub(super) fn reset_time(value: u64) -> String {
    // JavaScript Date's valid range is entirely within exact integer f64 values.
    if value > 8_640_000_000_000_000 {
        return "Unknown".into();
    }
    js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(value as f64))
        .to_locale_string("default", &js_sys::Object::new())
        .into()
}
#[cfg(test)]
#[path = "format/tests.rs"]
mod tests;
