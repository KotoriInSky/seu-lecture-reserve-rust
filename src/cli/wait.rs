//! Read-only polling: `watch` and waiting for a lecture to open.
use super::exit::{CliError, ErrorKind};
use super::session::Session;
use super::signal::{self, Phase};
use super::{Ctx, WatchArgs, commands, log, output};
use crate::{
    api::{Availability, Listing},
    domain::{Lecture, matches_preferences},
    schedule::{self, MAX_REQUESTS, ServerClock},
};
use anyhow::{Result, ensure};
use chrono::Utc;
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

/// Reads `queryActivityList.do` within the per-run request budget and keeps
/// the server clock estimate current.
pub struct Poller<'a> {
    ctx: &'a Ctx,
    session: &'a mut Session,
    pub requests: u32,
    pub clock: ServerClock,
}
impl<'a> Poller<'a> {
    pub fn new(ctx: &'a Ctx, session: &'a mut Session) -> Result<(Self, Listing)> {
        let mut poller = Self {
            ctx,
            session,
            requests: 0,
            clock: ServerClock::sync(Utc::now().fixed_offset(), Utc::now(), Utc::now()),
        };
        let listing = poller.read()?;
        Ok((poller, listing))
    }
    pub fn read(&mut self) -> Result<Listing> {
        ensure!(
            self.requests < MAX_REQUESTS,
            "本次运行请求次数已达上限 {MAX_REQUESTS}，停止轮询"
        );
        self.requests += 1;
        let sent = Utc::now();
        let listing = self.session.read(self.ctx, |c| c.lectures())?;
        let received = Utc::now();
        self.clock = ServerClock::sync(listing.server_time, sent, received);
        log::debug(format!(
            "查询讲座列表 #{} 用时 {}ms，服务器时钟偏差 {:+}ms",
            self.requests,
            (received - sent).num_milliseconds(),
            self.clock.offset().num_milliseconds()
        ));
        Ok(listing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitEnd {
    /// No target is "not open" any more and at least one is open.
    Opened,
    /// No target is "not open", but none is open either (full, closed, …).
    Settled,
    TimedOut,
    Stopped,
    /// Still not open 60 s after the published opening time.
    Missed,
}

fn availability(listing: &Listing, id: &str) -> Option<Availability> {
    listing.states.get(id).map(|s| s.availability)
}

fn settled(listing: &Listing, ids: &[String]) -> Option<WaitEnd> {
    if ids
        .iter()
        .any(|id| availability(listing, id) == Some(Availability::NotOpen))
    {
        None
    } else if ids
        .iter()
        .any(|id| availability(listing, id) == Some(Availability::Open))
    {
        Some(WaitEnd::Opened)
    } else {
        Some(WaitEnd::Settled)
    }
}

/// Bottom status line: redrawn in place on a terminal, once a minute when
/// redirected, never under `--json`/`-q`. Cleared when dropped.
struct StatusLine {
    enabled: bool,
    live: bool,
    width: usize,
    last_plain: Option<Instant>,
}
impl StatusLine {
    fn new(ctx: &Ctx) -> Self {
        let enabled = !ctx.quiet && !ctx.json;
        Self {
            enabled,
            live: enabled && std::io::stderr().is_terminal(),
            width: 0,
            last_plain: None,
        }
    }
    fn show(&mut self, text: &str) {
        if !self.enabled {
            return;
        }
        if self.live {
            // Wide (CJK) characters take two columns.
            let width: usize = text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            let pad = self.width.saturating_sub(width);
            eprint!("\r{text}{}", " ".repeat(pad));
            let _ = std::io::stderr().flush();
            self.width = width;
        } else if self
            .last_plain
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            eprintln!("{text}");
            self.last_plain = Some(Instant::now());
        }
    }
    fn clear(&mut self) {
        if self.live && self.width > 0 {
            eprint!("\r{}\r", " ".repeat(self.width));
            let _ = std::io::stderr().flush();
            self.width = 0;
        }
    }
}
impl Drop for StatusLine {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Prints a line per target whose status text changed since the last call.
struct Changes(BTreeMap<String, String>);
impl Changes {
    fn report(&mut self, ctx: &Ctx, line: &mut StatusLine, listing: &Listing, ids: &[String]) {
        let stamp = chrono::Local::now().format("%H:%M:%S");
        for id in ids {
            let status = listing.statuses.get(id).cloned().unwrap_or("未知".into());
            if self.0.get(id) != Some(&status) {
                let title = listing
                    .lectures
                    .iter()
                    .find(|l| &l.id == id)
                    .map(|l| l.title.as_str())
                    .unwrap_or(id);
                line.clear();
                ctx.info(format!("[{stamp}] {status} — {title}"));
                self.0.insert(id.clone(), status);
            }
        }
    }
}

/// Wait until none of `ids` is "not open". Uses the opening time and the
/// server clock when known (`docs/CLI_SPEC.md` §5.2), else `fallback`.
pub fn wait_for_open(
    ctx: &Ctx,
    session: &mut Session,
    ids: &[String],
    window: Duration,
    fallback: Duration,
) -> Result<(Listing, WaitEnd)> {
    let _phase = signal::enter(Phase::Waiting);
    let deadline = Instant::now() + window;
    let (mut poller, mut listing) = Poller::new(ctx, session)?;
    let mut status = StatusLine::new(ctx);
    let mut changes = Changes(BTreeMap::new());
    changes.report(ctx, &mut status, &listing, ids);
    let mut announced = false;
    loop {
        if let Some(end) = settled(&listing, ids) {
            return Ok((listing, end));
        }
        let opens_at = ids
            .iter()
            .filter(|id| availability(&listing, id) == Some(Availability::NotOpen))
            .filter_map(|id| listing.states[id].opens_at)
            .min();
        let delay = match opens_at {
            Some(at) => {
                let left = at - poller.clock.now();
                if !announced {
                    ensure!(
                        left.to_std().unwrap_or_default() <= window,
                        "开放时间 {} 距今 {}，超出等待上限 {} 分钟；请在开放前 30 分钟内启动",
                        at.format("%m-%d %H:%M:%S"),
                        schedule::format_delta(left),
                        window.as_secs() / 60
                    );
                    ctx.info(format!(
                        "等待开放：{}（服务器时间，距今 {}，本机时钟偏差 {:+.1}s）；Ctrl+C 停止等待",
                        at.format("%H:%M:%S"),
                        schedule::format_delta(left),
                        poller.clock.offset().num_milliseconds() as f64 / 1000.0
                    ));
                    announced = true;
                }
                let Some(d) = schedule::poll_delay(left) else {
                    return Ok((listing, WaitEnd::Missed));
                };
                let phrase = if left > chrono::TimeDelta::zero() {
                    format!("距开放 {}", schedule::format_delta(left))
                } else {
                    format!("已过开放时间 {}", schedule::format_delta(-left))
                };
                status.show(&format!(
                    "⏳ {} {} · {phrase} · 已查询 {} 次 · Ctrl+C 停止等待",
                    poller.clock.now().format("%H:%M:%S"),
                    first_status(&listing, ids),
                    poller.requests
                ));
                d
            }
            None => {
                if !announced {
                    ctx.info(format!(
                        "目标未开放且没有开放时间，每 {} 秒刷新一次；Ctrl+C 停止等待",
                        fallback.as_secs()
                    ));
                    announced = true;
                }
                status.show(&format!(
                    "⏳ {} {} · 已查询 {} 次 · Ctrl+C 停止等待",
                    chrono::Local::now().format("%H:%M:%S"),
                    first_status(&listing, ids),
                    poller.requests
                ));
                fallback
            }
        };
        let now = Instant::now();
        if now + delay > deadline {
            let slept = signal::sleep(deadline.saturating_duration_since(now));
            return Ok((
                listing,
                if slept {
                    WaitEnd::TimedOut
                } else {
                    WaitEnd::Stopped
                },
            ));
        }
        log::debug(format!("{}ms 后再次查询", delay.as_millis()));
        if !signal::sleep(delay) {
            return Ok((listing, WaitEnd::Stopped));
        }
        listing = poller.read()?;
        changes.report(ctx, &mut status, &listing, ids);
    }
}

/// Status text of the first target still waiting, e.g. `未开放（0/150）`.
fn first_status(listing: &Listing, ids: &[String]) -> String {
    ids.iter()
        .find(|id| availability(listing, id) == Some(Availability::NotOpen))
        .or(ids.first())
        .and_then(|id| listing.statuses.get(id))
        .cloned()
        .unwrap_or_default()
}

pub fn targets(listing: &Listing, matches: impl Fn(&Lecture) -> bool) -> Vec<String> {
    listing
        .lectures
        .iter()
        .filter(|l| matches(l))
        .map(|l| l.id.clone())
        .collect()
}

pub fn watch(ctx: &Ctx, args: &WatchArgs, slot: &mut Option<Session>) -> Result<()> {
    let mut config = ctx.config.clone();
    args.filter.apply(&mut config);
    config.validate()?;
    let window = match (args.until, args.timeout) {
        (Some(until), _) => schedule::until_today(until, chrono::Local::now())?,
        (None, Some(t)) => t,
        (None, None) => Duration::from_secs(config.booking.wait_timeout_seconds),
    };
    if args.save {
        ctx.save(&config)?;
    }
    let preferences = config.filter.preferences();
    let session = commands::session(ctx, slot, config.network.system_proxy)?;
    let _phase = signal::enter(Phase::Waiting);
    let deadline = Instant::now() + window;
    let (mut poller, mut listing) = Poller::new(ctx, session)?;
    let ids = targets(&listing, |l| matches_preferences(l, &preferences));
    if ids.is_empty() {
        return Err(
            CliError::new(ErrorKind::NoCandidates, "没有符合筛选条件的讲座")
                .hint("用 list 查看完整标题与类别")
                .into(),
        );
    }
    ctx.info(format!(
        "监控 {} 场讲座，每 {} 秒刷新，最长 {} 分钟；Ctrl+C 停止。",
        ids.len(),
        args.interval.as_secs(),
        window.as_secs().div_ceil(60)
    ));
    let mut status = StatusLine::new(ctx);
    let mut changes = Changes(BTreeMap::new());
    changes.report(ctx, &mut status, &listing, &ids);
    let end = loop {
        if args.exit_on_open && settled(&listing, &ids) == Some(WaitEnd::Opened) {
            break WaitEnd::Opened;
        }
        let now = Instant::now();
        if now >= deadline {
            break WaitEnd::TimedOut;
        }
        status.show(&format!(
            "⏳ {} 监控 {} 场 · 已查询 {} 次 · 剩余 {} · Ctrl+C 停止",
            chrono::Local::now().format("%H:%M:%S"),
            ids.len(),
            poller.requests,
            schedule::format_delta(chrono::TimeDelta::from_std(deadline - now).unwrap_or_default())
        ));
        if !signal::sleep(args.interval.min(deadline - now)) {
            break WaitEnd::Stopped;
        }
        if Instant::now() >= deadline {
            break WaitEnd::TimedOut;
        }
        listing = poller.read()?;
        changes.report(ctx, &mut status, &listing, &ids);
    };
    drop(status);
    let polls = poller.requests;
    session.client.save_session()?;
    let end_text = match end {
        WaitEnd::Opened => "目标已开放",
        WaitEnd::TimedOut => "已到监控时限",
        _ => "已停止监控",
    };
    if ctx.json {
        let shown: Vec<_> = listing
            .lectures
            .iter()
            .filter(|l| ids.contains(&l.id))
            .cloned()
            .collect();
        let mut value =
            output::listing_json(&listing, &shown, &[], chrono::Local::now().fixed_offset());
        value["end"] = serde_json::json!(match end {
            WaitEnd::Opened => "opened",
            WaitEnd::TimedOut => "timeout",
            _ => "stopped",
        });
        value["requests"] = polls.into();
        output::print_json(&value)?;
    } else {
        ctx.info(format!("{end_text}（共 {polls} 次查询）。"));
    }
    if end == WaitEnd::Stopped {
        return Err(CliError::new(ErrorKind::Cancelled, "已停止监控").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::parse_listing;
    use serde_json::json;

    fn listing(seats: u64, now: &str) -> Listing {
        parse_listing(&json!({"code":0,"datas":{
            "xtdqsj": now,"hdlbList":[{
                "WID":"a","JZMC":"讲座","JZXL_DISPLAY":"其他","JZDD":"九龙湖校区","FBZT":"1",
                "JZSJ":"2026-10-27 18:30:00","HDJSSJ":"2026-10-27 20:30:00",
                "YYKSSJ":"2026-10-26 19:00:00","YYJSSJ":"2026-10-27 12:00:00","HDZRS":"150"}],
            "hdrsList":[{"HD_WID":"a","YYRS":seats}],"xsxxList":[]}}))
        .unwrap()
    }

    #[test]
    fn waiting_ends_only_when_no_target_is_not_open() {
        let ids = vec!["a".to_owned()];
        assert_eq!(settled(&listing(0, "2026-10-26 18:59:59"), &ids), None);
        assert_eq!(
            settled(&listing(0, "2026-10-26 19:00:00"), &ids),
            Some(WaitEnd::Opened)
        );
        assert_eq!(
            settled(&listing(150, "2026-10-26 19:00:01"), &ids),
            Some(WaitEnd::Settled)
        );
        assert_eq!(
            settled(&listing(0, "2026-10-26 18:00:00"), &[]),
            Some(WaitEnd::Settled)
        );
    }
}
