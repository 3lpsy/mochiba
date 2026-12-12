use super::*;
use crate::{Schedule, WorkflowDefinition, WorkflowTarget};
use gatehouse_wire::SessionId;

#[test]
fn parses_wildcards_steps_lists_ranges_and_names() {
    let expr = CronExpression::parse("*/15 5-45/10 1,15 JAN-MAR MON-FRI").unwrap_err();
    // 5-45 is invalid for hours (max 23).
    assert_ne!(expr.0, "");

    let expr = CronExpression::parse("5-45/10 9,17 1,15 JAN-MAR,dec MON-FRI").unwrap();
    assert_eq!(
        expr.minutes,
        (1 << 5) | (1 << 15) | (1 << 25) | (1 << 35) | (1 << 45)
    );
    assert_eq!(expr.hours, (1 << 9) | (1 << 17));
    assert_eq!(expr.days_of_month, (1 << 1) | (1 << 15));
    assert_eq!(expr.months, (1 << 1) | (1 << 2) | (1 << 3) | (1 << 12));
    assert_eq!(expr.days_of_week, 0b0011_1110);

    let step_start = CronExpression::parse("5/15 * * * *").unwrap();
    assert_eq!(
        step_start.minutes,
        (1 << 5) | (1 << 20) | (1 << 35) | (1 << 50)
    );
}

#[test]
fn handles_dow_sunday_and_fri_sun_while_rejecting_reversed_ranges() {
    let fri_sun = CronExpression::parse("0 9 * * FRI-SUN").unwrap();
    assert_eq!(fri_sun.days_of_week, (1 << 5) | (1 << 6) | (1 << 0));

    let sat_sun = CronExpression::parse("0 9 * * SAT-SUN").unwrap();
    assert_eq!(sat_sun.days_of_week, (1 << 6) | (1 << 0));

    let all_days = CronExpression::parse("0 9 * * 0-7").unwrap();
    assert_eq!(all_days.days_of_week, 0b0111_1111);

    let sun_zero = CronExpression::parse("0 9 * * 0").unwrap();
    let sun_seven = CronExpression::parse("0 9 * * 7").unwrap();
    let sun_name = CronExpression::parse("0 9 * * SUN").unwrap();
    assert_eq!(sun_zero.days_of_week, 1);
    assert_eq!(sun_seven.days_of_week, 1);
    assert_eq!(sun_name.days_of_week, 1);

    assert!(CronExpression::parse("0 9 * * 5-2").is_err());
    assert!(CronExpression::parse("0 9 * * FRI-TUE").is_err());
    assert!(CronExpression::parse("0 9 * * SAT-MON").is_err());
}

#[test]
fn rejects_impossible_dates_and_handles_leap_days() {
    assert!(CronExpression::parse("0 0 31 2 *").is_err());
    assert!(CronExpression::parse("0 0 30 2 *").is_err());
    assert!(CronExpression::parse("0 0 31 4,6,9,11 *").is_err());

    let leap = CronExpression::parse("0 0 29 2 *").unwrap();
    let feb29_2024 = u64::try_from(civil_to_unix(2024, 2, 29, 0, 0)).unwrap();
    let feb29_2028 = u64::try_from(civil_to_unix(2028, 2, 29, 0, 0)).unwrap();
    assert_eq!(leap.next_after(feb29_2024, 0), Some(feb29_2028));

    // 2100 is not a leap year, so 2096 jumps to 2104 (8-year span).
    let feb29_2096 = u64::try_from(civil_to_unix(2096, 2, 29, 0, 0)).unwrap();
    let feb29_2104 = u64::try_from(civil_to_unix(2104, 2, 29, 0, 0)).unwrap();
    assert_eq!(leap.next_after(feb29_2096, 0), Some(feb29_2104));
}

#[test]
fn vixie_dom_dow_union_vs_single_field_restriction() {
    // 2026-06-01 is Monday.
    let start = u64::try_from(civil_to_unix(2026, 6, 1, 0, 0)).unwrap();
    // Both restricted: 15th OR Friday -> 2026-06-05 (Fri) comes before 2026-06-15!
    let both = CronExpression::parse("0 9 15 * FRI").unwrap();
    let expected_fri = u64::try_from(civil_to_unix(2026, 6, 5, 9, 0)).unwrap();
    assert_eq!(both.next_after(start, 0), Some(expected_fri));

    // Only DOM restricted: must be 15th.
    let dom_only = CronExpression::parse("0 9 15 * *").unwrap();
    let expected_15 = u64::try_from(civil_to_unix(2026, 6, 15, 9, 0)).unwrap();
    assert_eq!(dom_only.next_after(start, 0), Some(expected_15));
}

#[test]
fn timezone_offsets_and_posix_etc_gmt_inversion() {
    assert_eq!(parse_timezone_offset_minutes("UTC"), Ok(0));
    assert_eq!(parse_timezone_offset_minutes("Z"), Ok(0));
    assert_eq!(parse_timezone_offset_minutes("+05:30"), Ok(330));
    assert_eq!(parse_timezone_offset_minutes("-05:00"), Ok(-300));
    assert_eq!(parse_timezone_offset_minutes("UTC+14:00"), Ok(840));
    assert_eq!(parse_timezone_offset_minutes("UTC-12:00"), Ok(-720));
    // POSIX Etc/GMT+5 == UTC-05:00 == -300 min; Etc/GMT-5 == UTC+05:00 == +300 min.
    assert_eq!(parse_timezone_offset_minutes("Etc/GMT+5"), Ok(-300));
    assert_eq!(parse_timezone_offset_minutes("Etc/GMT-5"), Ok(300));
    assert_eq!(parse_timezone_offset_minutes("Etc/GMT+0"), Ok(0));
    assert!(parse_timezone_offset_minutes("Etc/GMT+13").is_err());
    assert!(parse_timezone_offset_minutes("+14:30").is_err());
    assert!(parse_timezone_offset_minutes("-12:30").is_err());
    assert!(parse_timezone_offset_minutes("America/New_York").is_err());

    // 09:00 at Etc/GMT+5 (UTC-5) == 14:00 UTC.
    let daily = CronExpression::parse("0 9 * * *").unwrap();
    let midnight = u64::try_from(civil_to_unix(2026, 6, 1, 0, 0)).unwrap();
    let expected = u64::try_from(civil_to_unix(2026, 6, 1, 14, 0)).unwrap();
    assert_eq!(
        daily.next_after(
            midnight,
            parse_timezone_offset_minutes("Etc/GMT+5").unwrap()
        ),
        Some(expected)
    );
}

#[test]
fn schedule_backwards_compat_and_mutual_exclusivity() {
    let legacy: Schedule =
        serde_json::from_str(r#"{"start_at":1700000000,"interval_seconds":300}"#).unwrap();
    assert!(legacy.is_valid());
    assert!(!legacy.is_cron());

    let cron: Schedule =
        serde_json::from_str(r#"{"cron":"0 9 * * MON-FRI","timezone":"Etc/GMT+5"}"#).unwrap();
    assert!(cron.is_valid());
    assert!(cron.is_cron());

    let both = Schedule {
        start_at: 1_700_000_000,
        interval_seconds: Some(300),
        cron: Some("0 9 * * *".into()),
        timezone: None,
    };
    assert!(!both.is_valid());

    let def = WorkflowDefinition {
        name: "Cron job".into(),
        source_session: SessionId::new(),
        target: WorkflowTarget::Thread,
        steps: vec!["Check status".into()],
        schedule: Some(cron),
    };
    assert!(def.is_valid());
}

#[test]
fn next_after_handles_far_future_timestamps_without_overflow() {
    let every_minute = CronExpression::parse("* * * * *").unwrap();
    assert_eq!(every_minute.next_after(u64::MAX, 840), None);
    assert_eq!(every_minute.next_after(u64::MAX - 30, 60), None);
    assert_eq!(
        every_minute.next_after(u64::try_from(i64::MAX).unwrap(), 60),
        None
    );
}
