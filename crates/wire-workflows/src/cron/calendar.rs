/// Pure-integer Howard Hinnant civil calendar helpers (Gregorian 1970..=9999).
pub const MAX_UNIX_SECONDS: u64 = 253_402_300_799;

pub const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Converts a civil UTC date/time to Unix epoch seconds using Howard Hinnant's algorithm.
pub fn civil_to_unix(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60
}

/// Converts Unix epoch seconds to `(year, month 1..=12, day 1..=31, hour 0..=23, minute 0..=59, dow 0=Sun..=6=Sat)`.
pub fn unix_to_civil(unix_secs: i64) -> (i32, u8, u8, u8, u8, u8) {
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour = u8::try_from(secs_of_day / 3600).unwrap_or(0);
    let minute = u8::try_from((secs_of_day % 3600) / 60).unwrap_or(0);
    // 1970-01-01 was Thursday (4).
    let dow = u8::try_from((days + 4).rem_euclid(7)).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = i32::try_from(y + i64::from(m <= 2)).unwrap_or(1970);
    let month = u8::try_from(m).unwrap_or(1);
    let day = u8::try_from(d).unwrap_or(1);
    (year, month, day, hour, minute, dow)
}
