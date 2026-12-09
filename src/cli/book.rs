//! `book`: resolve targets, optionally wait for opening, confirm, submit.
use super::exit::{CliError, ErrorKind};
use super::interactive::{preselected, submit_hint};
use super::session::Session;
use super::submit::{self, SubmitOptions};
use super::wait::{WaitEnd, wait_for_open};
use super::{BookArgs, Ctx, commands, output};
use crate::{
    api::{Availability, Listing},
    config::OcrEngine,
    domain::{Lecture, filter_lectures, matches_preferences},
    ocr::Recognizer,
};
use anyhow::{Context, Result};
use serde_json::json;
use std::time::Duration;

fn usage(message: impl Into<String>, hint: &str) -> anyhow::Error {
    CliError::new(ErrorKind::Usage, message).hint(hint).into()
}
fn none(message: impl Into<String>, hint: &str) -> anyhow::Error {
    let error = CliError::new(ErrorKind::NoCandidates, message);
    if hint.is_empty() {
        error.into()
    } else {
        error.hint(hint).into()
    }
}

fn describe(listing: &Listing, l: &Lecture) -> String {
    format!(
        "{} | {} | {}",
        l.title,
        l.start.format("%m-%d %H:%M"),
        listing
            .statuses
            .get(&l.id)
            .map(String::as_str)
            .unwrap_or("未知")
    )
}

pub fn book(ctx: &Ctx, args: &BookArgs, slot: &mut Option<Session>) -> Result<()> {
    let mut config = ctx.config.clone();
    args.filter.apply(&mut config);
    if let Some(n) = args.captcha_retries {
        config.booking.captcha_retries = n;
    }
    if args.wait_open {
        config.booking.wait_open = true;
    }
    if let Some(t) = args.wait_timeout {
        config.booking.wait_timeout_seconds = t.as_secs().max(1);
    }
    if let Some(p) = args.poll_interval {
        config.booking.poll_interval_seconds = p.as_secs();
    }
    config.validate()?;
    if args.save {
        ctx.save(&config)?;
        ctx.info(format!("已把本次参数写回 {}", ctx.store.file.display()));
    }
    // OCR overrides apply to this run only and are never saved.
    let mut ocr_paths = config.ocr.clone();
    if let Some(p) = &args.ocr_model {
        ocr_paths.model = p.clone();
    }
    if let Some(p) = &args.ocr_charset {
        ocr_paths.dictionary = p.clone();
    }
    if let Some(p) = &args.ocr_runtime {
        ocr_paths.runtime = p.clone();
    }
    if let Some(engine) = args.ocr_engine {
        ocr_paths.engine = engine;
    }
    if !args.yes && !args.dry_run && !ctx.interactive() {
        return Err(usage(
            "预约需要人工确认，但当前禁止交互",
            "确认无误后加 --yes，或用 --dry-run 只查看计划",
        ));
    }
    // Load OCR before any network work so the submission path is warm.
    let mut ocr = if args.dry_run {
        None
    } else {
        if ocr_paths.engine == OcrEngine::Onnx && !ocr_paths.is_configured() {
            return Err(usage(
                "预约需要 OCR 模型、字符表和运行库",
                "运行 config set ocr.model/ocr.charset/ocr.runtime，或使用 --ocr-* 参数",
            ));
        }
        let ocr = Recognizer::load(&ocr_paths, &ctx.store.dir, config.network.system_proxy)
            .context("验证码识别加载失败")?;
        if let Recognizer::Vlm(vlm) = &ocr {
            ctx.info(format!(
                "验证码将发送到 {} 识别（{}）。",
                vlm.settings().host(),
                vlm.settings().model
            ));
        }
        Some(ocr)
    };

    let preferences = config.filter.preferences();
    let buffer = config.filter.buffer_minutes;
    let session = commands::session(ctx, slot, config.network.system_proxy)?;
    ctx.info("正在读取讲座……");
    let mut listing = session.read(ctx, |c| c.lectures())?;
    let mut booked = session.read(ctx, |c| c.bookings())?;
    let targets: Vec<Lecture> = listing
        .lectures
        .iter()
        .filter(|l| match &args.id {
            Some(id) => &l.id == id,
            None => matches_preferences(l, &preferences),
        })
        .cloned()
        .collect();
    if targets.is_empty() {
        return Err(none(
            "列表中没有匹配的讲座",
            "用 list 查看完整标题或 ID；标题需完整精确匹配",
        ));
    }
    if args.yes && targets.len() > 1 {
        return Err(usage(
            format!("--yes 只允许一个目标，当前匹配 {} 场", targets.len()),
            "改用 --id 指定单场",
        ));
    }
    let ids: Vec<String> = targets.iter().map(|l| l.id.clone()).collect();
    for l in &targets {
        ctx.info(format!("目标：{}", describe(&listing, l)));
    }

    let not_open: Vec<_> = ids
        .iter()
        .filter(|id| listing.states[*id].availability == Availability::NotOpen)
        .cloned()
        .collect();
    if !not_open.is_empty() {
        if !config.booking.wait_open {
            return Err(none("目标尚未开放", "加 --wait-open 等待开放"));
        }
        if args.dry_run {
            ctx.info("（演练）目标尚未开放；正式运行时会等待开放后继续。");
        } else {
            let window = Duration::from_secs(config.booking.wait_timeout_seconds);
            let fallback = Duration::from_secs(config.booking.poll_interval_seconds);
            let (fresh, end) = wait_for_open(ctx, session, &not_open, window, fallback)?;
            listing = fresh;
            match end {
                WaitEnd::Opened | WaitEnd::Settled => {}
                WaitEnd::Stopped => {
                    return Err(CliError::new(ErrorKind::Cancelled, "已停止等待，未提交").into());
                }
                WaitEnd::TimedOut => return Err(none("等待超时，目标仍未开放", "")),
                WaitEnd::Missed => {
                    return Err(none("开放时间已过 60 秒仍未开放", "到学校系统确认开放时间"));
                }
            }
            booked = session.read(ctx, |c| c.bookings())?;
        }
    }

    let candidates: Vec<Lecture> =
        filter_lectures(&listing.lectures, &preferences, &booked, buffer)?
            .into_iter()
            .filter(|l| ids.contains(&l.id))
            .chain(
                // A dry run may plan a target that is still waiting to open.
                listing
                    .lectures
                    .iter()
                    .filter(|l| args.dry_run && not_open.contains(&l.id))
                    .cloned(),
            )
            .collect();
    if candidates.is_empty() {
        if ids.iter().all(|id| booked.iter().any(|b| &b.id == id)) {
            ctx.info("目标已在预约记录中，无需提交。");
            return Ok(());
        }
        for l in targets.iter().filter(|l| !candidates.contains(l)) {
            let reason = match listing.states.get(&l.id).map(|s| s.availability) {
                Some(Availability::Open) => "与已有预约时间冲突".to_owned(),
                Some(_) => listing.statuses[&l.id].clone(),
                None => "已不在讲座列表中".to_owned(),
            };
            ctx.info(format!("不可提交：{} — {reason}", l.title));
        }
        return Err(none("目标当前不可预约", ""));
    }

    // Targets were named by --id/--title, so they are already the selection.
    let selected = preselected(&candidates, buffer)?;

    if args.dry_run {
        if ctx.json {
            output::print_json(&json!({
                "dry_run": true,
                "plan": selected.iter().map(|l| json!({
                    "id": l.id,
                    "title": l.title,
                    "status_code": listing.states[&l.id].availability,
                    "status_text": listing.statuses[&l.id],
                })).collect::<Vec<_>>(),
            }))?;
        } else {
            println!("（演练）将提交 {} 场，未发送任何写请求：", selected.len());
            for l in &selected {
                println!("  {}", describe(&listing, l));
            }
        }
        return Ok(());
    }
    ctx.info(submit_hint(&selected));
    let reports = submit::submit(
        ctx,
        session,
        ocr.as_mut().expect("OCR is loaded unless dry run"),
        &selected,
        SubmitOptions {
            buffer_minutes: buffer,
            captcha_retries: config.booking.captcha_retries,
            fast: args.fast,
        },
    )?;
    if ctx.json {
        output::print_json(&submit::reports_json(&reports, &selected))?;
    } else if ctx.quiet {
        for r in &reports {
            let title = selected
                .iter()
                .find(|l| l.id == r.id)
                .map_or(r.id.as_str(), |l| l.title.as_str());
            println!("[{}] {title}", submit::status_label(r.status));
        }
        println!("{}", submit::summary_line(&reports));
    } else {
        submit::print_reports(&reports, &selected);
    }
    submit::outcome(&reports)
}
