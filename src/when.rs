//! Understanding times. All times are *local wall-clock* times: "14:00" means
//! 14:00 on this computer's clock.
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime};

/// Persian and Arabic digits become 0-9, so "۱۴:۳۰" works too.
fn ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            _ => c,
        })
        .collect()
}

/// "14:00", "9:05", "2pm", "2:30 pm". A bare "2" is refused: 02:00 or 14:00?
fn clock(s: &str) -> Option<NaiveTime> {
    let (body, half) = if let Some(b) = s.strip_suffix("am") {
        (b.trim(), Some(false))
    } else if let Some(b) = s.strip_suffix("pm") {
        (b.trim(), Some(true))
    } else {
        (s, None)
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if half.is_some() => (body.parse::<u32>().ok()?, 0),
        _ => return None,
    };
    let h = match half {
        None => h,
        Some(_) if !(1..=12).contains(&h) => return None,
        Some(pm) => h % 12 + if pm { 12 } else { 0 },
    };
    NaiveTime::from_hms_opt(h, m, 0)
}

/// "+30m", "+2h", "+1d"
fn offset(s: &str) -> Option<Duration> {
    let s = s.strip_prefix('+')?;
    let unit = s.chars().last()?;
    let n: i64 = s[..s.len() - unit.len_utf8()].trim().parse().ok()?;
    if !(1..=100_000).contains(&n) {
        return None;
    }
    match unit {
        'm' => Some(Duration::minutes(n)),
        'h' => Some(Duration::hours(n)),
        'd' => Some(Duration::days(n)),
        _ => None,
    }
}

/// A full date and time as stored in files.
pub fn parse_stamp(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    if let Ok(z) = DateTime::parse_from_rfc3339(s) {
        return Some(z.with_timezone(&Local).naive_local());
    }
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
}

/// Turn what a person or a chat wrote into a moment in the future.
///
/// A bare time that has already passed today means tomorrow. Anything that
/// names a day explicitly and lies in the past is an error, never a guess.
pub fn parse_when(text: &str, now: NaiveDateTime) -> Result<NaiveDateTime, String> {
    let s = ascii_digits(text.trim()).to_lowercase();
    if let Some(d) = offset(&s) {
        return Ok(now + d);
    }
    if let Some(t) = clock(&s) {
        let today = now.date().and_time(t);
        return Ok(if today > now { today } else { today + Duration::days(1) });
    }
    let named = if let Some(r) = s.strip_prefix("today ") {
        clock(r.trim()).map(|t| now.date().and_time(t))
    } else if let Some(r) = s.strip_prefix("tomorrow ") {
        clock(r.trim()).map(|t| (now.date() + Duration::days(1)).and_time(t))
    } else {
        parse_stamp(&s.to_uppercase()).or_else(|| {
            let (d, t) = s.split_once(' ')?;
            Some(NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?.and_time(clock(t.trim())?))
        })
    };
    match named {
        Some(t) if t > now => Ok(t),
        Some(t) => Err(format!("{} is already in the past", t.format("%Y-%m-%d %H:%M"))),
        None => Err(format!(
            "cannot read the time '{text}'; use 14:00, 2pm, tomorrow 9:00, 2027-01-05 14:00, or +30m"
        )),
    }
}

/// For the quick-add box: find a time at the start or end of a sentence.
/// "14:00 check backup", "check backup at 14:00", "tomorrow 9:00 call bank".
pub fn split_when(text: &str, now: NaiveDateTime) -> (String, Option<NaiveDateTime>) {
    let w: Vec<&str> = text.split_whitespace().collect();
    for n in [2, 1] {
        if w.len() <= n {
            continue;
        }
        if let Ok(t) = parse_when(&w[..n].join(" "), now) {
            return (w[n..].join(" "), Some(t));
        }
        let cut = w.len() - n;
        if let Ok(t) = parse_when(&w[cut..].join(" "), now) {
            let mut head = &w[..cut];
            if head.len() > 1 && ["at", "um", "ساعت"].contains(&head[head.len() - 1]) {
                head = &head[..head.len() - 1];
            }
            return (head.join(" "), Some(t));
        }
    }
    (w.join(" "), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(s: &str) -> NaiveDateTime {
        parse_stamp(s).unwrap()
    }
    const NOW: &str = "2026-12-23 12:21";

    #[test]
    fn times() {
        for (input, want) in [
            ("14:00", "2026-12-23 14:00"),
            ("2pm", "2026-12-23 14:00"),
            ("2:30 PM", "2026-12-23 14:30"),
            ("12am", "2026-12-24 00:00"),
            ("12:21", "2026-12-24 12:21"), // exactly now counts as passed
            ("9:00", "2026-12-24 09:00"),
            ("۱۴:۳۰", "2026-12-23 14:30"),
            ("tomorrow 9:00", "2026-12-24 09:00"),
            ("2027-01-05 2pm", "2027-01-05 14:00"),
            ("2027-01-05T14:00", "2027-01-05 14:00"),
            ("+30m", "2026-12-23 12:51"),
            ("+2h", "2026-12-23 14:21"),
        ] {
            assert_eq!(parse_when(input, at(NOW)), Ok(at(want)), "{input}");
        }
        for bad in ["2", "25:00", "14:60", "today 9:00", "2020-01-01 10:00", "soon", "", "+", "+0m", "+5ü", "13pm"] {
            assert!(parse_when(bad, at(NOW)).is_err(), "{bad}");
        }
    }

    #[test]
    fn sentences() {
        let f = |s| split_when(s, at(NOW));
        let two = Some(at("2026-12-23 14:00"));
        assert_eq!(f("14:00 check backup"), ("check backup".into(), two));
        assert_eq!(f("check backup at 2 pm"), ("check backup".into(), two));
        assert_eq!(f("بررسی پشتیبان ساعت ۱۴:۰۰"), ("بررسی پشتیبان".into(), two));
        assert_eq!(f("tomorrow 9:00 call bank").1, Some(at("2026-12-24 09:00")));
        assert_eq!(f("buy 2 lamps"), ("buy 2 lamps".into(), None));
        assert_eq!(f("14:00"), ("14:00".into(), None)); // no title: leave it alone
    }
}
