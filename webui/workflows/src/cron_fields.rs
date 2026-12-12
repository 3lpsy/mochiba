use crate::time;
use dioxus::prelude::*;
use wire_workflows::cron::{CronExpression, parse_timezone_offset_minutes};

pub(crate) const CRON_PRESETS: [(&str, &str); 4] = [
    ("Hourly", "0 * * * *"),
    ("Daily 09:00", "0 9 * * *"),
    ("Weekdays 09:00", "0 9 * * 1-5"),
    ("Weekly Mon 09:00", "0 9 * * 1"),
];

pub(crate) const TIMEZONE_OPTIONS: [(&str, &str); 10] = [
    ("UTC", "UTC"),
    ("-08:00", "UTC-08:00"),
    ("-05:00", "UTC-05:00"),
    ("+00:00", "UTC+00:00"),
    ("+01:00", "UTC+01:00"),
    ("+05:30", "UTC+05:30"),
    ("+08:00", "UTC+08:00"),
    ("+09:00", "UTC+09:00"),
    ("Etc/GMT+5", "Etc/GMT+5 (UTC-05:00)"),
    ("Etc/GMT-5", "Etc/GMT-5 (UTC+05:00)"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CronPreview {
    pub description: String,
    pub next_runs: Vec<u64>,
}

/// Validates a 5-field cron expression and timezone offset, returning summary and next 3 run times.
pub(crate) fn evaluate_cron_preview(
    expr: &str,
    timezone: &str,
    now_unix_secs: u64,
) -> Result<CronPreview, String> {
    let parsed = CronExpression::parse(expr).map_err(|e| e.to_string())?;
    let tz_trimmed = timezone.trim();
    let offset = if tz_trimmed.is_empty() {
        0
    } else {
        parse_timezone_offset_minutes(tz_trimmed).map_err(|e| e.to_string())?
    };
    let next_runs = parsed.next_n(now_unix_secs, offset, 3);
    if next_runs.is_empty() {
        return Err("No matching run time found within 8 years.".into());
    }
    Ok(CronPreview {
        description: parsed.describe(),
        next_runs,
    })
}

pub(crate) fn is_preset_timezone(tz: &str) -> bool {
    TIMEZONE_OPTIONS.iter().any(|(value, _)| *value == tz)
}

#[component]
pub(crate) fn CronFields(mut cron_expr: Signal<String>, mut cron_tz: Signal<String>) -> Element {
    let mut use_custom_tz = use_signal(move || !is_preset_timezone(&cron_tz.peek()));
    let preview = evaluate_cron_preview(&cron_expr(), &cron_tz(), time::now_unix_secs());
    let select_value = if use_custom_tz() {
        "custom".to_owned()
    } else {
        cron_tz()
    };

    rsx! {
        div { class: "cron-section",
            label { "Cron expression (min hour dom month dow)"
                input {
                    required: true,
                    maxlength: "128",
                    placeholder: "0 9 * * 1-5",
                    value: "{cron_expr}",
                    oninput: move |e| cron_expr.set(e.value()),
                }
            }
            div { class: "cron-presets", role: "group", aria_label: "Cron presets",
                for (label, expr) in CRON_PRESETS {
                    button {
                        r#type: "button",
                        class: if cron_expr().trim() == expr { "cron-chip active" } else { "cron-chip" },
                        onclick: move |_| cron_expr.set(expr.to_owned()),
                        "{label}"
                    }
                }
            }
            label { "Timezone"
                select {
                    aria_label: "Cron timezone",
                    value: "{select_value}",
                    onchange: move |e| {
                        let val = e.value();
                        if val == "custom" {
                            use_custom_tz.set(true);
                        } else {
                            use_custom_tz.set(false);
                            cron_tz.set(val);
                        }
                    },
                    for (value, label) in TIMEZONE_OPTIONS {
                        option { value: "{value}", "{label}" }
                    }
                    option { value: "custom", "Custom offset (±HH:MM or Etc/GMT±H)" }
                }
            }
            if use_custom_tz() {
                label { "Custom timezone offset"
                    input {
                        required: true,
                        maxlength: "32",
                        placeholder: "+02:00 or Etc/GMT+5",
                        value: "{cron_tz}",
                        oninput: move |e| cron_tz.set(e.value()),
                    }
                }
            }
            match preview {
                Ok(info) => rsx! {
                    div { class: "cron-preview", role: "status",
                        strong { "{info.description}" }
                        small {
                            "Next 3 runs: "
                            {info.next_runs.iter().map(|ts| time::display(*ts)).collect::<Vec<_>>().join(" · ")}
                        }
                    }
                },
                Err(msg) => rsx! {
                    p { class: "cron-preview error", role: "alert", "{msg}" }
                },
            }
        }
    }
}
