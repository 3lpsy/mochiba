use super::calendar::days_in_month;

const MAX_EXPRESSION_LEN: usize = 128;
const MAX_LIST_ITEMS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronError(pub &'static str);

impl std::fmt::Display for CronError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for CronError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronExpression {
    pub minutes: u64,
    pub hours: u32,
    pub days_of_month: u32,
    pub months: u16,
    pub days_of_week: u8,
    pub dom_wildcard: bool,
    pub dow_wildcard: bool,
}

impl CronExpression {
    /// Parses a standard 5-field cron expression (`min hour dom month dow`).
    pub fn parse(expr: &str) -> Result<Self, CronError> {
        let trimmed = expr.trim();
        if trimmed.is_empty()
            || trimmed.len() > MAX_EXPRESSION_LEN
            || !trimmed.is_ascii()
            || trimmed.bytes().any(|b| b.is_ascii_control())
        {
            return Err(CronError(
                "cron expression must be 1..=128 printable ASCII chars",
            ));
        }
        let fields: Vec<&str> = trimmed.split_ascii_whitespace().collect();
        if fields.len() != 5 {
            return Err(CronError("cron expression must have exactly 5 fields"));
        }
        let (minutes, _) = parse_field(fields[0], 0, 59, FieldKind::Numeric)?;
        let (hours, _) = parse_field(fields[1], 0, 23, FieldKind::Numeric)?;
        let (month_days, is_month_day_wild) = parse_field(fields[2], 1, 31, FieldKind::Numeric)?;
        let (months, _) = parse_field(fields[3], 1, 12, FieldKind::Month)?;
        let (weekdays, is_weekday_wild) = parse_field(fields[4], 0, 7, FieldKind::DayOfWeek)?;
        let parsed = Self {
            minutes,
            hours: u32::try_from(hours).unwrap_or(0),
            days_of_month: u32::try_from(month_days).unwrap_or(0),
            months: u16::try_from(months).unwrap_or(0),
            days_of_week: u8::try_from(weekdays).unwrap_or(0),
            dom_wildcard: is_month_day_wild,
            dow_wildcard: is_weekday_wild,
        };
        if !parsed.is_calendar_date_possible() {
            return Err(CronError(
                "cron schedule can never match a valid calendar date",
            ));
        }
        Ok(parsed)
    }

    fn is_calendar_date_possible(&self) -> bool {
        if self.dom_wildcard {
            return true;
        }
        for month in 1..=12u8 {
            if (self.months & (1u16 << month)) == 0 {
                continue;
            }
            let max_day = days_in_month(2024, month);
            for day in 1..=max_day {
                if (self.days_of_month & (1u32 << day)) != 0 {
                    return true;
                }
            }
        }
        false
    }

    /// Returns a concise human-readable summary of the cron schedule.
    pub fn describe(&self) -> String {
        let all_min = self.minutes == ((1u64 << 60) - 1);
        let all_hours = self.hours == ((1u32 << 24) - 1);
        let all_months = self.months == (((1u16 << 13) - 1) ^ 1);
        if all_min && all_hours && self.dom_wildcard && self.dow_wildcard && all_months {
            return "Every minute".into();
        }
        if self.minutes.is_power_of_two()
            && all_hours
            && self.dom_wildcard
            && self.dow_wildcard
            && all_months
        {
            return format!("Hourly at :{:02}", self.minutes.trailing_zeros());
        }
        if self.minutes.is_power_of_two() && self.hours.is_power_of_two() && all_months {
            let h = self.hours.trailing_zeros();
            let m = self.minutes.trailing_zeros();
            if self.dom_wildcard && self.dow_wildcard {
                return format!("Daily at {h:02}:{m:02}");
            }
            if self.dom_wildcard && self.days_of_week == 0b0011_1110 {
                return format!("Weekdays at {h:02}:{m:02}");
            }
            if self.dom_wildcard && self.days_of_week == 0b0000_0010 {
                return format!("Weekly on Mon at {h:02}:{m:02}");
            }
        }
        format!(
            "Cron ({} min/hr, {} hr/day)",
            self.minutes.count_ones(),
            self.hours.count_ones()
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Numeric,
    Month,
    DayOfWeek,
}

fn parse_field(field: &str, min: u32, max: u32, kind: FieldKind) -> Result<(u64, bool), CronError> {
    let is_wildcard = field == "*";
    let items: Vec<&str> = field.split(',').collect();
    if items.is_empty() || items.len() > MAX_LIST_ITEMS {
        return Err(CronError("cron field item count out of bounds"));
    }
    let mut mask = 0u64;
    for item in items {
        if item.is_empty() {
            return Err(CronError("empty cron list item"));
        }
        let (base, step) = match item.split_once('/') {
            Some((b, s)) => {
                if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
                    return Err(CronError("invalid cron step"));
                }
                let step: u32 = s.parse().map_err(|_| CronError("invalid cron step"))?;
                if step == 0 || step > max {
                    return Err(CronError("cron step out of range"));
                }
                (b, step)
            }
            None => (item, 1),
        };
        let (start, end) = if base == "*" {
            (min, if kind == FieldKind::DayOfWeek { 6 } else { max })
        } else if let Some((a, b)) = base.split_once('-') {
            let start = parse_atom(a, min, max, kind, false)?;
            let end = parse_atom(b, min, max, kind, start > 0)?;
            if start > end {
                return Err(CronError("reversed cron range"));
            }
            (start, end)
        } else {
            let val = parse_atom(base, min, max, kind, false)?;
            if item.contains('/') {
                (val, if kind == FieldKind::DayOfWeek { 6 } else { max })
            } else {
                (val, val)
            }
        };
        let mut cur = start;
        while cur <= end {
            let bit = if kind == FieldKind::DayOfWeek && cur == 7 {
                0
            } else {
                cur
            };
            mask |= 1u64 << bit;
            cur = cur.saturating_add(step);
        }
    }
    if mask == 0 {
        return Err(CronError("cron field matched no values"));
    }
    Ok((mask, is_wildcard))
}

fn parse_atom(
    raw: &str,
    min: u32,
    max: u32,
    kind: FieldKind,
    sun_as_seven: bool,
) -> Result<u32, CronError> {
    if raw.is_empty() {
        return Err(CronError("empty cron value"));
    }
    if raw.bytes().all(|b| b.is_ascii_digit()) {
        let v: u32 = raw.parse().map_err(|_| CronError("invalid cron integer"))?;
        if v < min || v > max {
            return Err(CronError("cron integer out of range"));
        }
        return Ok(v);
    }
    let upper = raw.to_ascii_uppercase();
    match kind {
        FieldKind::Month => match upper.as_str() {
            "JAN" => Ok(1),
            "FEB" => Ok(2),
            "MAR" => Ok(3),
            "APR" => Ok(4),
            "MAY" => Ok(5),
            "JUN" => Ok(6),
            "JUL" => Ok(7),
            "AUG" => Ok(8),
            "SEP" => Ok(9),
            "OCT" => Ok(10),
            "NOV" => Ok(11),
            "DEC" => Ok(12),
            _ => Err(CronError("invalid month name")),
        },
        FieldKind::DayOfWeek => match upper.as_str() {
            "SUN" => Ok(if sun_as_seven { 7 } else { 0 }),
            "MON" => Ok(1),
            "TUE" => Ok(2),
            "WED" => Ok(3),
            "THU" => Ok(4),
            "FRI" => Ok(5),
            "SAT" => Ok(6),
            _ => Err(CronError("invalid weekday name")),
        },
        FieldKind::Numeric => Err(CronError("expected numeric cron field")),
    }
}
