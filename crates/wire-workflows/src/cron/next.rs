use super::{
    calendar::{MAX_UNIX_SECONDS, civil_to_unix, days_in_month, unix_to_civil},
    parse::CronExpression,
};

const MAX_LOOKAHEAD_YEARS: i32 = 8;

impl CronExpression {
    /// Computes the next matching Unix timestamp strictly after `after_unix_secs` in the given UTC offset.
    pub fn next_after(&self, after_unix_secs: u64, tz_offset_minutes: i32) -> Option<u64> {
        if after_unix_secs >= MAX_UNIX_SECONDS {
            return None;
        }
        let offset_secs = i64::from(tz_offset_minutes) * 60;
        let start_utc =
            i64::try_from((after_unix_secs / 60).checked_add(1)?.checked_mul(60)?).ok()?;
        let local_start = start_utc.checked_add(offset_secs)?;
        let (mut year, mut month, mut day, mut hour, mut minute, _) = unix_to_civil(local_start);
        let max_year = (year + MAX_LOOKAHEAD_YEARS).min(9999);
        while year <= max_year {
            if (self.months & (1u16 << month)) == 0 {
                if let Some(next_m) = next_set_u64(u64::from(self.months), u32::from(month) + 1, 12)
                {
                    month = u8::try_from(next_m).ok()?;
                    day = 1;
                    hour = 0;
                    minute = 0;
                } else {
                    year += 1;
                    month = 1;
                    day = 1;
                    hour = 0;
                    minute = 0;
                }
                continue;
            }
            let max_day = days_in_month(year, month);
            if day > max_day || !self.is_day_matching(year, month, day) {
                day += 1;
                hour = 0;
                minute = 0;
                if day > max_day {
                    day = 1;
                    month += 1;
                    if month > 12 {
                        month = 1;
                        year += 1;
                    }
                }
                continue;
            }
            if (self.hours & (1u32 << hour)) == 0 {
                if let Some(next_h) = next_set_u64(u64::from(self.hours), u32::from(hour) + 1, 23) {
                    hour = u8::try_from(next_h).ok()?;
                    minute = 0;
                } else {
                    day += 1;
                    hour = 0;
                    minute = 0;
                }
                continue;
            }
            if (self.minutes & (1u64 << minute)) == 0 {
                if let Some(next_min) = next_set_u64(self.minutes, u32::from(minute) + 1, 59) {
                    minute = u8::try_from(next_min).ok()?;
                } else {
                    hour += 1;
                    minute = 0;
                    if hour > 23 {
                        hour = 0;
                        day += 1;
                    }
                }
                continue;
            }
            let local_ts = civil_to_unix(year, month, day, hour, minute);
            let utc_ts = local_ts - offset_secs;
            if utc_ts > 0 {
                let candidate = u64::try_from(utc_ts).ok()?;
                if candidate > after_unix_secs && candidate <= MAX_UNIX_SECONDS {
                    return Some(candidate);
                }
            }
            minute += 1;
            if minute > 59 {
                minute = 0;
                hour += 1;
                if hour > 23 {
                    hour = 0;
                    day += 1;
                }
            }
        }
        None
    }

    /// Computes up to `count` upcoming matching timestamps strictly after `after_unix_secs`.
    pub fn next_n(&self, after_unix_secs: u64, tz_offset_minutes: i32, count: usize) -> Vec<u64> {
        let mut results = Vec::with_capacity(count);
        let mut cursor = after_unix_secs;
        for _ in 0..count {
            let Some(next) = self.next_after(cursor, tz_offset_minutes) else {
                break;
            };
            results.push(next);
            cursor = next;
        }
        results
    }

    fn is_day_matching(&self, year: i32, month: u8, day: u8) -> bool {
        let month_day_hit = (self.days_of_month & (1u32 << day)) != 0;
        let (_, _, _, _, _, weekday) = unix_to_civil(civil_to_unix(year, month, day, 12, 0));
        let weekday_hit = (self.days_of_week & (1u8 << weekday)) != 0;
        if !self.dom_wildcard && !self.dow_wildcard {
            month_day_hit || weekday_hit
        } else {
            month_day_hit && weekday_hit
        }
    }
}

fn next_set_u64(mask: u64, from: u32, max: u32) -> Option<u32> {
    if from > max {
        return None;
    }
    let shifted = mask >> from;
    if shifted == 0 {
        return None;
    }
    let candidate = from + shifted.trailing_zeros();
    (candidate <= max).then_some(candidate)
}
