//! Menu flows reachable from the REPL. Every prompt goes through [`Prompt`],
//! so `Esc` returns one level up and never submits anything.
use super::commands;
use super::prompt::{Prompt, Step, next};
use super::session::{Session, credentials};
use super::submit::{self, SubmitOptions};
use super::wait::{WaitEnd, targets, wait_for_open};
use super::{Ctx, output};
use crate::{
    api::Availability,
    config::{Config, OcrEngine, OcrPaths},
    domain::{Lecture, filter_lectures, matches_preferences, selected_conflicts},
    ocr::Recognizer,
    storage,
    vlm::{ENV_API_KEY, ENV_MODEL, VlmSettings},
};
use anyhow::{Result, ensure};
use std::{path::PathBuf, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Book,
    List,
    Preferences,
    Ocr,
    SwitchAccount,
}

pub fn menu(prompt: &mut impl Prompt) -> Result<Step<MenuAction>> {
    let mut actions = vec![
        ("查询并选择讲座预约", MenuAction::Book),
        ("只读查询讲座", MenuAction::List),
        ("修改筛选与网络偏好", MenuAction::Preferences),
        ("配置验证码识别", MenuAction::Ocr),
    ];
    if storage::persistence_available() {
        actions.push(("更换账号", MenuAction::SwitchAccount));
    }
    let labels: Vec<_> = actions.iter().map(|(l, _)| (*l).to_owned()).collect();
    let i = next!(prompt.select("主菜单", &labels));
    Ok(Step::Next(actions[i].1))
}

/// Run menu actions until `Esc` at the menu returns to the prompt.
pub fn run_menu(ctx: &mut Ctx, prompt: &mut impl Prompt, slot: &mut Option<Session>) -> Result<()> {
    loop {
        let Step::Next(action) = menu(prompt)? else {
            return Ok(());
        };
        run_action(ctx, prompt, slot, action)?;
    }
}

pub fn run_action(
    ctx: &mut Ctx,
    prompt: &mut impl Prompt,
    slot: &mut Option<Session>,
    action: MenuAction,
) -> Result<()> {
    match action {
        MenuAction::Book => book(ctx, prompt, slot),
        MenuAction::List => commands::list(ctx, &Default::default(), slot),
        MenuAction::Preferences => {
            match edit_preferences(prompt, &ctx.config)? {
                Step::Next(config) => persist(ctx, config)?,
                Step::Back => println!("已放弃更改。"),
            }
            Ok(())
        }
        MenuAction::Ocr => {
            match edit_ocr(prompt, &ctx.config, &ctx.store.dir)? {
                Step::Next(config) => persist(ctx, config)?,
                Step::Back => println!("已放弃更改。"),
            }
            Ok(())
        }
        MenuAction::SwitchAccount => {
            credentials(ctx, true)?;
            *slot = None;
            let session = ctx.store.session_path();
            if session.exists() {
                std::fs::remove_file(session)?;
            }
            println!("已更换账号，下次读取时重新登录。");
            Ok(())
        }
    }
}

fn persist(ctx: &mut Ctx, config: Config) -> Result<()> {
    if ctx.writable {
        ctx.store.write(&config)?;
    } else {
        println!("旧配置未迁移，本次修改只在当前会话中生效。");
    }
    ctx.config = config;
    Ok(())
}

fn split_values(text: &str) -> Vec<String> {
    text.split(['；', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Edit a copy of the filter and network settings; `Back` discards all edits.
pub fn edit_preferences(prompt: &mut impl Prompt, current: &Config) -> Result<Step<Config>> {
    println!(
        "多个值用分号分隔；留空表示不限。指定讲座名称会优先于类别和校区条件，仍检查类型和冲突。"
    );
    let mut config = current.clone();
    let f = &mut config.filter;
    f.titles = split_values(&next!(prompt.text(
        "指定讲座完整名称：",
        &f.titles.join("；"),
        "【线上】示例讲座；【线下】另一场讲座（多个用分号分隔，留空不限）"
    )));
    f.categories = split_values(&next!(prompt.text(
        "讲座类别：",
        &f.categories.join("；"),
        "人文与科学素养系列讲座_其他（留空不限）"
    )));
    f.campuses = split_values(&next!(prompt.text(
        "校区：",
        &f.campuses.join("；"),
        "九龙湖校区；四牌楼校区；丁家桥校区（留空不限）"
    )));
    f.online = next!(prompt.confirm("包括线上讲座？", f.online));
    f.offline = next!(prompt.confirm("包括线下讲座？", f.offline));
    f.buffer_minutes = loop {
        let text = next!(prompt.text(
            "场次间缓冲分钟数（0 表示首尾相接允许）：",
            &f.buffer_minutes.to_string(),
            "0 或 15，范围 0–1440"
        ));
        match text.trim().parse::<i64>() {
            Ok(v) if (0..=1440).contains(&v) => break v,
            _ => println!("缓冲时间应为 0–1440 之间的整数。"),
        }
    };
    config.network.system_proxy = next!(prompt.confirm(
        "通过系统代理访问学校？通常选择否。",
        config.network.system_proxy
    ));
    Ok(Step::Next(config))
}

/// Choose the captcha engine, then fill in what it needs. VLM settings are
/// only read from `.env`/the environment and shown here, never stored.
pub fn edit_ocr(
    prompt: &mut impl Prompt,
    current: &Config,
    data_dir: &std::path::Path,
) -> Result<Step<Config>> {
    let options = [
        "本地 ONNX 模型（ddddocr，离线）".to_owned(),
        "VLM 接口（OpenAI 兼容，读取 .env）".to_owned(),
    ];
    let engine = match next!(prompt.select("验证码识别方式", &options)) {
        0 => OcrEngine::Onnx,
        _ => OcrEngine::Vlm,
    };
    if engine == OcrEngine::Onnx {
        let mut config = next!(edit_ocr_paths(prompt, current));
        config.ocr.engine = OcrEngine::Onnx;
        return Ok(Step::Next(config));
    }
    match VlmSettings::load(data_dir) {
        Ok(settings) => println!("VLM 配置：{}", settings.summary()),
        Err(e) => println!(
            "VLM 配置不完整：{e:#}
请在 {} 或当前目录的 .env 中设置 {ENV_MODEL}、{ENV_API_KEY} 等，详见 docs/OCR_SETUP.md。",
            data_dir.join(".env").display()
        ),
    }
    let mut config = current.clone();
    config.ocr.engine = OcrEngine::Vlm;
    Ok(Step::Next(config))
}

fn edit_ocr_paths(prompt: &mut impl Prompt, current: &Config) -> Result<Step<Config>> {
    let mut ask =
        |label: &str, initial: &std::path::Path, example: &str| -> Result<Step<PathBuf>> {
            let text = next!(prompt.text(label, &initial.to_string_lossy(), example));
            let path = PathBuf::from(text.trim().trim_matches('"'));
            ensure!(path.is_file(), "文件不存在：{}", path.display());
            Ok(Step::Next(path))
        };
    let old = &current.ocr;
    let ocr = OcrPaths {
        engine: old.engine,
        model: next!(ask(
            "ddddocr common_old.onnx 文件：",
            &old.model,
            r"E:\ocr\common_old.onnx（可把文件拖进终端）"
        )),
        dictionary: next!(ask(
            "配套 ddddocr 字符配置 JSON 文件：",
            &old.dictionary,
            r"E:\ocr\ddddocr-charset.json"
        )),
        runtime: next!(ask(
            "ONNX Runtime 动态库（Windows .dll / Linux .so）：",
            &old.runtime,
            r"E:\ocr\onnxruntime\lib\onnxruntime.dll"
        )),
    };
    Ok(Step::Next(Config {
        ocr,
        ..current.clone()
    }))
}

/// Multi-select with conflict re-selection. `Next(empty)` means nothing chosen.
pub fn choose_lectures(
    prompt: &mut impl Prompt,
    candidates: &[Lecture],
    last_selected: &[String],
    buffer_minutes: i64,
) -> Result<Step<Vec<Lecture>>> {
    let labels: Vec<_> = candidates
        .iter()
        .enumerate()
        .map(|(i, l)| {
            format!(
                "{} · {} · {}",
                i + 1,
                l.title,
                l.start.format("%m-%d %H:%M")
            )
        })
        .collect();
    let mut defaults: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter(|(_, l)| last_selected.contains(&l.id))
        .map(|(i, _)| i)
        .collect();
    loop {
        let chosen = next!(prompt.multi_select("选择本次预约的讲座：", &labels, &defaults));
        let selected: Vec<_> = chosen.iter().map(|&i| candidates[i].clone()).collect();
        let conflicts = selected_conflicts(&selected, buffer_minutes)?;
        if conflicts.is_empty() {
            return Ok(Step::Next(selected));
        }
        println!("以下所选讲座时间冲突，请重新选择：");
        for (a, b) in conflicts {
            let title = |id: &str| {
                selected
                    .iter()
                    .find(|l| l.id == id)
                    .map(|l| l.title.as_str())
                    .unwrap_or("")
            };
            println!("  {} ↔ {}", title(&a), title(&b));
        }
        defaults = chosen;
    }
}

/// Lectures named by title are already chosen: take every candidate, but
/// refuse the whole set if they conflict with each other.
pub fn preselected(candidates: &[Lecture], buffer_minutes: i64) -> Result<Vec<Lecture>> {
    let conflicts = selected_conflicts(candidates, buffer_minutes)?;
    if conflicts.is_empty() {
        return Ok(candidates.to_vec());
    }
    let title = |id: &str| {
        candidates
            .iter()
            .find(|l| l.id == id)
            .map_or(id.to_owned(), |l| l.title.clone())
    };
    let pairs: Vec<_> = conflicts
        .iter()
        .map(|(a, b)| format!("{} ↔ {}", title(a), title(b)))
        .collect();
    anyhow::bail!(
        "指定的讲座时间互相冲突，未提交：{}；请调整讲座名称后重试",
        pairs.join("；")
    )
}

/// Bottom hint shown right before submitting; no extra confirmation.
pub fn submit_hint(selected: &[Lecture]) -> String {
    let titles: Vec<_> = selected.iter().map(|l| l.title.as_str()).collect();
    format!(
        "▶ 有余票，开始提交 {} 场：{} · Ctrl+C 可在当前场次核验后停止",
        selected.len(),
        titles.join("、")
    )
}

pub fn book(ctx: &mut Ctx, prompt: &mut impl Prompt, slot: &mut Option<Session>) -> Result<()> {
    let mut config = ctx.config.clone();
    // Load OCR before waiting so submission can start the moment seats open.
    if config.ocr.engine == OcrEngine::Onnx && !config.ocr.is_configured() {
        println!("预约需要配置验证码识别。");
        match edit_ocr(prompt, &config, &ctx.store.dir)? {
            Step::Next(c) => config = c,
            Step::Back => return Ok(()),
        }
    }
    let mut ocr = Recognizer::load(&config.ocr, &ctx.store.dir, config.network.system_proxy)?;
    if let Recognizer::Vlm(vlm) = &ocr {
        println!(
            "验证码将发送到 {} 识别（{}）。",
            vlm.settings().host(),
            vlm.settings().model
        );
    }
    let preferences = config.filter.preferences();
    let buffer_minutes = config.filter.buffer_minutes;
    let ctx_ref: &Ctx = ctx;
    let session = commands::session(ctx_ref, slot, config.network.system_proxy)?;
    println!("正在验证登录会话并读取讲座……");
    let mut listing = session.read(ctx_ref, |c| c.lectures())?;
    let mut booked = session.read(ctx_ref, |c| c.bookings())?;
    session.client.save_session()?;
    println!(
        "当前 {} 场讲座，{} 条已有预约记录。",
        listing.lectures.len(),
        booked.len()
    );
    output::print_lectures(&listing, &listing.lectures);
    let mut candidates = filter_lectures(&listing.lectures, &preferences, &booked, buffer_minutes)?;
    if candidates.is_empty() && !preferences.titles.is_empty() {
        let waiting: Vec<_> = targets(&listing, |l| matches_preferences(l, &preferences))
            .into_iter()
            .filter(|id| listing.states[id].availability == Availability::NotOpen)
            .collect();
        if !waiting.is_empty() {
            let window = Duration::from_secs(config.booking.wait_timeout_seconds);
            let fallback = Duration::from_secs(config.booking.poll_interval_seconds);
            let (fresh, end) = wait_for_open(ctx_ref, session, &waiting, window, fallback)?;
            listing = fresh;
            match end {
                WaitEnd::Opened => println!("目标讲座已开放。"),
                WaitEnd::Settled => println!("目标讲座不再显示为未开放。"),
                WaitEnd::TimedOut => println!("等待超时，目标仍未开放。"),
                WaitEnd::Missed => println!("开放时间已过 60 秒仍未开放，停止等待。"),
                WaitEnd::Stopped => {
                    println!("已停止等待，返回主菜单。");
                    return Ok(());
                }
            }
            booked = session.read(ctx_ref, |c| c.bookings())?;
            candidates = filter_lectures(&listing.lectures, &preferences, &booked, buffer_minutes)?;
        }
    }
    if candidates.is_empty() {
        println!("当前没有符合筛选条件且可预约的讲座。");
        return Ok(());
    }
    let selected = if preferences.titles.is_empty() {
        match choose_lectures(
            prompt,
            &candidates,
            &config.last_selected_ids,
            buffer_minutes,
        )? {
            Step::Back => return Ok(()),
            Step::Next(s) if s.is_empty() => {
                println!("未选择讲座，返回主菜单。");
                return Ok(());
            }
            Step::Next(s) => s,
        }
    } else {
        preselected(&candidates, buffer_minutes)?
    };
    config.last_selected_ids = selected.iter().map(|l| l.id.clone()).collect();
    println!("{}", submit_hint(&selected));
    let reports = submit::submit(
        ctx_ref,
        session,
        &mut ocr,
        &selected,
        SubmitOptions {
            buffer_minutes,
            captcha_retries: config.booking.captcha_retries,
            fast: false,
        },
    )?;
    submit::print_reports(&reports, &selected);
    persist(ctx, config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::prompt::{Answer, Scripted};
    use chrono::{FixedOffset, TimeZone};

    fn lecture(id: &str, hour: u32) -> Lecture {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        Lecture {
            id: id.into(),
            title: format!("讲座{id}"),
            category: "其他".into(),
            campus: "九龙湖校区".into(),
            location: "报告厅".into(),
            start: tz.with_ymd_and_hms(2026, 10, 27, hour, 0, 0).unwrap(),
            end: tz.with_ymd_and_hms(2026, 10, 27, hour + 1, 0, 0).unwrap(),
            online: false,
            reservable: true,
        }
    }

    #[test]
    fn esc_at_menu_goes_back_without_action() {
        let mut p = Scripted::new([Answer::Back]);
        assert_eq!(menu(&mut p).unwrap(), Step::Back);
        let mut p = Scripted::new([Answer::Select(1)]);
        assert_eq!(menu(&mut p).unwrap(), Step::Next(MenuAction::List));
    }

    #[test]
    fn esc_mid_edit_discards_every_change() {
        let config = Config::default();
        let mut p = Scripted::new([Answer::Text("甲；乙"), Answer::Text("类别"), Answer::Back]);
        assert_eq!(edit_preferences(&mut p, &config).unwrap(), Step::Back);
        assert!(p.answers.is_empty());
    }

    #[test]
    fn completed_edit_returns_new_config_and_reasks_bad_buffer() {
        let config = Config::default();
        let mut p = Scripted::new([
            Answer::Text("甲；乙"),
            Answer::Text(""),
            Answer::Text("九龙湖校区"),
            Answer::Confirm(false),
            Answer::Confirm(true),
            Answer::Text("abc"),
            Answer::Text("2000"),
            Answer::Text("15"),
            Answer::Confirm(true),
        ]);
        let Step::Next(c) = edit_preferences(&mut p, &config).unwrap() else {
            panic!("expected edited config");
        };
        assert_eq!(c.filter.titles, ["甲", "乙"]);
        assert!(c.filter.categories.is_empty());
        assert!(!c.filter.online && c.filter.offline);
        assert_eq!(c.filter.buffer_minutes, 15);
        assert!(c.network.system_proxy);
        assert_eq!(config, Config::default());
    }

    #[test]
    fn conflicting_selection_is_asked_again() {
        let candidates = [lecture("a", 9), lecture("b", 9), lecture("c", 13)];
        let mut p = Scripted::new([Answer::Multi(vec![0, 1]), Answer::Multi(vec![0, 2])]);
        let Step::Next(chosen) = choose_lectures(&mut p, &candidates, &[], 0).unwrap() else {
            panic!("expected selection");
        };
        let ids: Vec<_> = chosen.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["a", "c"]);
        assert_eq!(p.asked.len(), 2);
        let mut p = Scripted::new([Answer::Back]);
        assert_eq!(
            choose_lectures(&mut p, &candidates, &[], 0).unwrap(),
            Step::Back
        );
    }

    #[test]
    fn named_lectures_are_taken_without_reselection_unless_they_conflict() {
        let ok = [lecture("a", 9), lecture("c", 13)];
        let ids: Vec<_> = preselected(&ok, 0)
            .unwrap()
            .into_iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(ids, ["a", "c"]);
        let clash = [lecture("a", 9), lecture("b", 9)];
        assert!(
            preselected(&clash, 0)
                .unwrap_err()
                .to_string()
                .contains("冲突")
        );
        assert!(submit_hint(&ok).contains("2 场"));
    }
}
