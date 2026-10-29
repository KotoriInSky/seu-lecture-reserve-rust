//! Waiting for a lecture to open: server clock estimate, polling cadence and
//! the hard limits from `docs/CLI_SPEC.md` §5.2.
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, FixedOffset, Local, NaiveTime, TimeDelta, Utc};
use std::time::Duration;

/// Longest allowed wait window for `watch` and `book --wait-open`.
pub const MAX_WAIT: Duration = Duration::from_secs(30 * 60);
/// Upper bound on school requests issued by one waiting run.
pub const MAX_REQUESTS: u32 = 500;
/// Read-only polling interval floor when the opening time is unknown.
pub const MIN_INTERVAL: Duration = Duration::from_secs(5);

/// Estimate of the school server's clock relative to this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerClock {
    offset: TimeDelta,
}
impl ServerClock {
    /// `server_time` (`xtdqsj`) has whole-second resolution, so the true time lies
    /// in `[t, t+1s)`; the midpoint of that second is compared with the midpoint
    /// of the request round trip.
    pub fn sync(
        server_time: DateTime<FixedOffset>,
        sent: DateTime<Utc>,
        received: DateTime<Utc>,
    ) -> Self {
        let local_mid = sent + (received - sent) / 2;
        let server_mid = server_time.to_utc() + TimeDelta::milliseconds(500);
        Self {
            offset: server_mid - local_mid,
        }
    }
    pub fn now(&self) -> DateTime<FixedOffset> {
        self.at(Utc::now())
    }
    pub fn at(&self, local: DateTime<Utc>) -> DateTime<FixedOffset> {
        (local + self.offset).with_timezone(&FixedOffset::east_opt(8 * 3600).unwrap())
    }
    pub fn offset(&self) -> TimeDelta {
        self.offset
    }
}

/// Delay before the next poll given the time left until opening (negative once
/// open). Never sleeps past the check one second before opening. `None` means
/// the lecture is still not open 60 s after its opening time: stop waiting.
pub fn poll_delay(until_open: TimeDelta) -> Option<Duration> {
    let ms = until_open.num_milliseconds();
    let band: i64 = match ms {
        m if m > 10 * 60_000 => 60_000,
        m if m > 5 * 60_000 => 15_000,
        m if m > 60_000 => 5_000,
        m if m > 10_000 => 1_000,
        m if m > -10_000 => 500,
        m if m > -60_000 => 1_000,
        _ => return None,
    };
    let delay = if ms > 1_000 {
        band.min(ms - 1_000)
    } else {
        band
    };
    Some(Duration::from_millis(delay.max(0) as u64))
}

/// `500ms`, `5s`, `30m`, `1h`, or bare seconds.
pub fn parse_duration(text: &str) -> Result<Duration> {
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let n: u64 = number
        .parse()
        .with_context(|| format!("无效时长 {text}；示例：5s、30m"))?;
    Ok(match unit {
        "ms" => Duration::from_millis(n),
        "" | "s" => Duration::from_secs(n),
        "m" | "min" => Duration::from_secs(n * 60),
        "h" => Duration::from_secs(n * 3600),
        _ => bail!("无效时长单位 {unit}；可用 ms、s、m、h"),
    })
}

/// A wait window: positive and at most [`MAX_WAIT`].
pub fn parse_window(text: &str) -> Result<Duration> {
    let d = parse_duration(text)?;
    ensure!(
        !d.is_zero() && d <= MAX_WAIT,
        "等待时长应在 1 秒到 30 分钟之间"
    );
    Ok(d)
}

/// A read-only polling interval: at least [`MIN_INTERVAL`].
pub fn parse_interval(text: &str) -> Result<Duration> {
    let d = parse_duration(text)?;
    ensure!(d >= MIN_INTERVAL, "轮询间隔不能小于 5 秒");
    Ok(d)
}

/// `HH:MM` or `HH:MM:SS`, local time.
pub fn parse_clock(text: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
        .with_context(|| format!("无效时刻 {text}；示例：19:00"))
}

/// Remaining time until `until` today; must be in the future and within the window.
pub fn until_today(until: NaiveTime, now: DateTime<Local>) -> Result<Duration> {
    let left = until - now.time();
    ensure!(left > TimeDelta::zero(), "{until} 已经过去");
    let left = left.to_std()?;
    ensure!(left <= MAX_WAIT, "等待窗口不能超过 30 分钟（{until} 太远）");
    Ok(left)
}

pub fn format_delta(d: TimeDelta) -> String {
    let secs = d.num_seconds().abs();
    let sign = if d < TimeDelta::zero() { "-" } else { "" };
    match secs {
        s if s >= 3600 => format!("{sign}{}h{:02}m", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{sign}{}m{:02}s", s / 60, s % 60),
        s => format!("{sign}{s}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn ms(n: i64) -> TimeDelta {
        TimeDelta::milliseconds(n)
    }
    fn delay(n: i64) -> Option<u64> {
        poll_delay(ms(n)).map(|d| d.as_millis() as u64)
    }

    #[test]
    fn cadence_follows_spec_table() {
        assert_eq!(delay(20 * 60_000), Some(60_000));
        assert_eq!(delay(7 * 60_000), Some(15_000));
        assert_eq!(delay(3 * 60_000), Some(5_000));
        assert_eq!(delay(30_000), Some(1_000));
        assert_eq!(delay(5_000), Some(500));
        assert_eq!(delay(-5_000), Some(500));
        assert_eq!(delay(-30_000), Some(1_000));
        assert_eq!(delay(-60_001), None);
    }

    #[test]
    fn never_sleeps_past_the_pre_open_check() {
        assert_eq!(delay(1_300), Some(300));
        assert_eq!(delay(10_600), Some(1_000));
        assert_eq!(delay(9_600), Some(500));
        assert_eq!(delay(61_500), Some(5_000));
        assert_eq!(delay(1_000), Some(500));
    }

    #[test]
    fn total_requests_over_a_full_window_stay_under_budget() {
        let mut t = ms(30 * 60_000);
        let mut polls = 0;
        while let Some(d) = poll_delay(t) {
            t -= TimeDelta::from_std(d).unwrap().max(ms(1));
            polls += 1;
        }
        assert!(polls < MAX_REQUESTS, "{polls} polls");
        // 20 polls at 0.5 s in the first 10 s after opening.
        let after_open = (0..)
            .scan(ms(0), |t, _| {
                let d = poll_delay(*t)?;
                *t -= TimeDelta::from_std(d).unwrap();
                Some(*t)
            })
            .take_while(|t| *t > ms(-10_000))
            .count();
        assert_eq!(after_open, 19);
    }

    #[test]
    fn server_clock_uses_round_trip_midpoint() {
        let sent = Utc.with_ymd_and_hms(2026, 10, 26, 10, 59, 58).unwrap();
        let received = sent + ms(400);
        // Server clock reads 19:00:00 (UTC+8) = 11:00:00 UTC, 2 s ahead of us.
        let server = FixedOffset::east_opt(8 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 10, 26, 19, 0, 0)
            .unwrap();
        let clock = ServerClock::sync(server, sent, received);
        assert_eq!(clock.offset(), ms(2_300));
        assert_eq!(clock.at(received), server + ms(700));
    }

    #[test]
    fn durations_and_windows_are_validated() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("5").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("30m").unwrap(), MAX_WAIT);
        assert!(parse_duration("5x").is_err());
        assert!(parse_duration("abc").is_err());
        assert!(parse_window("31m").is_err());
        assert!(parse_window("0s").is_err());
        assert!(parse_interval("4s").is_err());
        assert_eq!(parse_interval("10s").unwrap(), Duration::from_secs(10));
    }

    #[test]
    fn until_must_be_soon_and_in_the_future() {
        let now = Local.with_ymd_and_hms(2026, 10, 26, 18, 50, 0).unwrap();
        let t = parse_clock("19:00").unwrap();
        assert_eq!(until_today(t, now).unwrap(), Duration::from_secs(600));
        assert!(until_today(parse_clock("18:00").unwrap(), now).is_err());
        assert!(until_today(parse_clock("19:30:01").unwrap(), now).is_err());
        assert!(parse_clock("7pm").is_err());
        assert_eq!(format_delta(TimeDelta::seconds(83)), "1m23s");
        assert_eq!(format_delta(TimeDelta::seconds(-4)), "-4s");
    }
}
