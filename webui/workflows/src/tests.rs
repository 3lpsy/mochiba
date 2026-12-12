use wire_workflows::Schedule;

use crate::cron_fields::{evaluate_cron_preview, is_preset_timezone};
use crate::time;

#[test]
fn cron_preview_computes_three_future_runs_and_rejects_invalid() {
    // 2026-06-01 00:00:00 UTC (Monday)
    let anchor = 1_780_272_000;
    let preview = evaluate_cron_preview("0 9 * * FRI-SUN", "Etc/GMT+5", anchor).unwrap();
    assert_eq!(preview.next_runs.len(), 3);
    assert!(preview.next_runs[0] > anchor);
    assert!(preview.next_runs[1] > preview.next_runs[0]);
    assert!(preview.next_runs[2] > preview.next_runs[1]);
    assert_ne!(preview.description, "");

    assert!(evaluate_cron_preview("0 0 31 2 *", "UTC", anchor).is_err());
    assert!(evaluate_cron_preview("0 9 * * *", "Invalid/Zone", anchor).is_err());
}

#[test]
fn cadence_formats_cron_with_non_utc_timezone() {
    let schedule = Schedule {
        start_at: 0,
        interval_seconds: None,
        cron: Some("0 * * * *".into()),
        timezone: Some("-05:00".into()),
    };
    let text = time::cadence(Some(&schedule));
    assert!(text.contains("Hourly"));
    assert!(text.contains("-05:00"));
    assert!(is_preset_timezone("UTC"));
    assert!(is_preset_timezone("Etc/GMT+5"));
    assert!(!is_preset_timezone("+03:30"));
}
