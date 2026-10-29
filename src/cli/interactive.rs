//! Menu flows reachable from the REPL. Every prompt goes through [`Prompt`],
//! so `Esc` returns one level up and never submits anything.
use super::commands;
use super::prompt::{Prompt, Step, next};
use super::session::{Session, credentials, sms};
use super::{Ctx, output};
use crate::{
    auth::{SchoolClient, SessionExpired},
    batch::{Backend, BatchOptions, ItemStatus, SubmitOutcome, run_batch},
    config::{Config, Credentials, OcrPaths},
    domain::{Lecture, filter_lectures, selected_conflicts},
    ocr::Ocr,
    storage,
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
        ("配置 OCR 文件", MenuAction::Ocr),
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
            match edit_ocr_paths(prompt, &ctx.config)? {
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
    f.titles = split_values(&next!(
        prompt.text("指定讲座完整名称：", &f.titles.join("；"))
    ));
    f.categories = split_values(&next!(prompt.text("讲座类别：", &f.categories.join("；"))));
    f.campuses = split_values(&next!(prompt.text("校区：", &f.campuses.join("；"))));
    f.online = next!(prompt.confirm("包括线上讲座？", f.online));
    f.offline = next!(prompt.confirm("包括线下讲座？", f.offline));
    f.buffer_minutes = loop {
        let text = next!(prompt.text(
            "场次间缓冲分钟数（0 表示首尾相接允许）：",
            &f.buffer_minutes.to_string()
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

pub fn edit_ocr_paths(prompt: &mut impl Prompt, current: &Config) -> Result<Step<Config>> {
    let mut ask = |label: &str, initial: &std::path::Path| -> Result<Step<PathBuf>> {
        let text = next!(prompt.text(label, &initial.to_string_lossy()));
        let path = PathBuf::from(text.trim().trim_matches('"'));
        ensure!(path.is_file(), "文件不存在：{}", path.display());
        Ok(Step::Next(path))
    };
    let old = &current.ocr;
    let ocr = OcrPaths {
        model: next!(ask("ddddocr common_old.onnx 文件：", &old.model)),
        dictionary: next!(ask("配套 ddddocr 字符配置 JSON 文件：", &old.dictionary)),
        runtime: next!(ask(
            "ONNX Runtime 动态库（Windows .dll / Linux .so）：",
            &old.runtime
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

/// Final gate before any write; `Esc` is treated as "no".
pub fn confirm_submit(prompt: &mut impl Prompt, count: usize) -> Result<bool> {
    Ok(matches!(
        prompt.confirm(
            &format!("开始预约选中的 {count} 场讲座？将向学校系统提交预约"),
            false
        )?,
        Step::Next(true)
    ))
}

struct LiveBackend<'a> {
    ctx: &'a Ctx,
    client: &'a SchoolClient,
    credentials: &'a Credentials,
    ocr: &'a mut Ocr,
}
impl Backend for LiveBackend<'_> {
    fn bookings(&mut self) -> Result<Vec<Lecture>> {
        self.client.bookings()
    }
    fn reauthenticate(&mut self) -> Result<()> {
        println!("会话已失效，正在重新认证。");
        self.client.clear_session()?;
        let ctx = self.ctx;
        self.client.login(self.credentials, || sms(ctx))
    }
    fn is_auth_error(&self, error: &anyhow::Error) -> bool {
        error.downcast_ref::<SessionExpired>().is_some()
    }
    fn submit(&mut self, lecture: &Lecture) -> SubmitOutcome {
        println!("正在处理：{}", lecture.title);
        if let Err(e) = self.client.precheck(&lecture.id) {
            return if self.is_auth_error(&e) {
                SubmitOutcome::AuthExpired
            } else {
                SubmitOutcome::Failed(e.to_string())
            };
        }
        let image = match self.client.captcha() {
            Ok(image) => image,
            Err(e) => {
                return if self.is_auth_error(&e) {
                    SubmitOutcome::AuthExpired
                } else {
                    SubmitOutcome::Failed("验证码获取失败".into())
                };
            }
        };
        let prediction = match self.ocr.recognize(&image) {
            Ok(s) => s,
            Err(_) => {
                println!("验证码未识别为四位数字，将在次数限制内刷新重试。");
                std::thread::sleep(Duration::from_secs(1));
                return SubmitOutcome::CaptchaRejected;
            }
        };
        let outcome = self.client.reserve(&lecture.id, &prediction);
        if matches!(outcome, SubmitOutcome::CaptchaRejected) {
            std::thread::sleep(Duration::from_secs(1));
        }
        outcome
    }
}

pub fn book(ctx: &mut Ctx, prompt: &mut impl Prompt, slot: &mut Option<Session>) -> Result<()> {
    match prompt.confirm("修改上次的筛选偏好？", false)? {
        Step::Back => return Ok(()),
        Step::Next(true) => match edit_preferences(prompt, &ctx.config)? {
            Step::Next(config) => persist(ctx, config)?,
            Step::Back => {
                println!("已放弃更改，返回主菜单。");
                return Ok(());
            }
        },
        Step::Next(false) => {}
    }
    let mut config = ctx.config.clone();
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
        let waiting = listing.lectures.iter().any(|l| {
            preferences.titles.contains(&l.title)
                && listing
                    .statuses
                    .get(&l.id)
                    .is_some_and(|s| s.starts_with("未开放"))
        });
        if waiting {
            println!(
                "目标讲座尚未开放，程序会保持登录并每 5 秒刷新一次状态，最多等待 30 分钟；按 Ctrl+C 退出。"
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(30 * 60);
            loop {
                std::thread::sleep(Duration::from_secs(5));
                listing = session.read(ctx_ref, |c| c.lectures())?;
                booked = session.read(ctx_ref, |c| c.bookings())?;
                let stamp = chrono::Local::now().format("%H:%M:%S");
                let mut still_waiting = false;
                for l in listing
                    .lectures
                    .iter()
                    .filter(|l| preferences.titles.contains(&l.title))
                {
                    let status = listing
                        .statuses
                        .get(&l.id)
                        .map(String::as_str)
                        .unwrap_or("未知");
                    println!("[{stamp}] {status} — {}", l.title);
                    still_waiting |= status.starts_with("未开放");
                }
                candidates =
                    filter_lectures(&listing.lectures, &preferences, &booked, buffer_minutes)?;
                if !candidates.is_empty() {
                    println!("[{stamp}] 目标讲座已开放，继续选择。");
                    break;
                }
                if !still_waiting {
                    println!("[{stamp}] 目标讲座不再显示为未开放，停止等待。");
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    println!("[{stamp}] 已等待 30 分钟仍未开放，停止等待。");
                    break;
                }
            }
        }
    }
    if candidates.is_empty() {
        println!("当前没有符合筛选条件且可预约的讲座。");
        return Ok(());
    }
    let selected = match choose_lectures(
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
    };
    config.last_selected_ids = selected.iter().map(|l| l.id.clone()).collect();
    if !config.ocr.is_configured() {
        println!("预约需要配置本地 OCR 模型。");
        match edit_ocr_paths(prompt, &config)? {
            Step::Next(c) => config = c,
            Step::Back => return Ok(()),
        }
    }
    let mut ocr = Ocr::load(&config.ocr)?;
    if !confirm_submit(prompt, selected.len())? {
        println!("未提交任何预约。");
        return persist(ctx, config);
    }
    let credentials = session.credentials(ctx_ref)?.clone();
    let mut backend = LiveBackend {
        ctx: ctx_ref,
        client: &session.client,
        credentials: &credentials,
        ocr: &mut ocr,
    };
    let reports = run_batch(
        &mut backend,
        &selected,
        BatchOptions {
            buffer_minutes,
            captcha_retries: config.booking.captcha_retries.into(),
        },
    )?;
    println!("\n本次预约结果：");
    for report in reports {
        let status = match report.status {
            ItemStatus::Success => "成功",
            ItemStatus::Failed => "失败",
            ItemStatus::Skipped => "跳过",
            ItemStatus::Uncertain => "结果待核实",
        };
        let title = selected
            .iter()
            .find(|l| l.id == report.id)
            .map(|l| l.title.as_str())
            .unwrap_or(&report.id);
        println!("[{status}] {title} — {}", report.reason);
    }
    session.client.save_session()?;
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
    fn esc_on_confirmation_never_submits() {
        assert!(!confirm_submit(&mut Scripted::new([Answer::Back]), 1).unwrap());
        assert!(!confirm_submit(&mut Scripted::new([Answer::Confirm(false)]), 1).unwrap());
        assert!(confirm_submit(&mut Scripted::new([Answer::Confirm(true)]), 1).unwrap());
    }
}
