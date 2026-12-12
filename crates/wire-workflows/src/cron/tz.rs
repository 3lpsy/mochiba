use super::parse::CronError;

/// Parses UTC, Z, `±HH:MM`, `UTC±H[:MM]`, or POSIX-inverted `Etc/GMT±H` into signed offset minutes.
pub fn parse_timezone_offset_minutes(tz: &str) -> Result<i32, CronError> {
    let s = tz.trim();
    if matches!(
        s,
        "UTC" | "Z" | "Etc/GMT" | "Etc/GMT0" | "Etc/GMT+0" | "Etc/GMT-0"
    ) {
        return Ok(0);
    }
    if let Some(rest) = s.strip_prefix("Etc/GMT") {
        let (sign, digits) = rest
            .strip_prefix('+')
            .map(|d| (-1i32, d))
            .or_else(|| rest.strip_prefix('-').map(|d| (1i32, d)))
            .ok_or(CronError("invalid Etc/GMT timezone"))?;
        if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(CronError("invalid Etc/GMT offset"));
        }
        let hours: i32 = digits
            .parse()
            .map_err(|_| CronError("invalid Etc/GMT offset"))?;
        // POSIX Etc/GMT+H means UTC-H (west of Greenwich, up to 12); Etc/GMT-H means UTC+H (up to 14).
        let max_hours = if sign < 0 { 12 } else { 14 };
        if hours > max_hours {
            return Err(CronError("Etc/GMT offset out of range"));
        }
        return Ok(sign * hours * 60);
    }
    let body = s.strip_prefix("UTC").unwrap_or(s);
    let (sign, rest) = body
        .strip_prefix('+')
        .map(|r| (1i32, r))
        .or_else(|| body.strip_prefix('-').map(|r| (-1i32, r)))
        .ok_or(CronError("unsupported timezone format"))?;
    let (h_str, m_str) = match rest.split_once(':') {
        Some((h, m)) => (h, m),
        None if s.starts_with("UTC") => (rest, "00"),
        None => return Err(CronError("offset must use ±HH:MM format")),
    };
    if !(1..=2).contains(&h_str.len())
        || m_str.len() != 2
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
        || (!s.starts_with("UTC") && h_str.len() != 2)
    {
        return Err(CronError("invalid timezone offset digits"));
    }
    let hours: i32 = h_str
        .parse()
        .map_err(|_| CronError("invalid timezone hours"))?;
    let minutes: i32 = m_str
        .parse()
        .map_err(|_| CronError("invalid timezone minutes"))?;
    if minutes >= 60 {
        return Err(CronError("timezone minutes must be 00..=59"));
    }
    let total = sign * (hours * 60 + minutes);
    if !(-720..=840).contains(&total) {
        return Err(CronError(
            "timezone offset must be between -12:00 and +14:00",
        ));
    }
    Ok(total)
}
