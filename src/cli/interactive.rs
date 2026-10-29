//! The 1.x menu flow, now backed by `config.json`. REPL work lands in M2.
use super::Ctx;
use super::session::{Session, credentials, open_client, sms};
use crate::{
    auth::{SchoolClient, SessionExpired},
    batch::{Backend, BatchOptions, ItemStatus, SubmitOutcome, run_batch},
    config::{Config, Credentials, OcrPaths},
    domain::{Lecture, filter_lectures, selected_conflicts},
    ocr::Ocr,
    storage,
};
use anyhow::{Context, Result, ensure};
use inquire::{Confirm, MultiSelect, Select, Text};
use std::{path::PathBuf, time::Duration};

fn persist(ctx: &Ctx, config: &Config) -> Result<()> {
    if ctx.writable {
        ctx.store.write(config)
    } else {
        println!("旧配置未迁移，本次修改不会保存。");
        Ok(())
    }
}

fn paths(ctx: &Ctx, config: &mut Config) -> Result<()> {
    let old = config.ocr.clone();
    let path = |label: &str, initial: &std::path::Path| -> Result<PathBuf> {
        let initial = initial.to_string_lossy();
        let text = Text::new(label).with_initial_value(&initial).prompt()?;
        let path = PathBuf::from(text.trim().trim_matches('"'));
        ensure!(path.is_file(), "文件不存在：{}", path.display());
        Ok(path)
    };
    config.ocr = OcrPaths {
        model: path("ddddocr common_old.onnx 文件：", &old.model)?,
        dictionary: path("配套 ddddocr 字符配置 JSON 文件：", &old.dictionary)?,
        runtime: path(
            "ONNX Runtime 动态库（Windows .dll / Linux .so）：",
            &old.runtime,
        )?,
    };
    persist(ctx, config)
}

fn values(prompt: &str, initial: &[String]) -> Result<Vec<String>> {
    let text = Text::new(prompt)
        .with_initial_value(&initial.join("；"))
        .prompt()?;
    Ok(text
        .split(['；', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}

fn preferences(ctx: &Ctx, config: &mut Config) -> Result<()> {
    println!(
        "多个值用分号分隔；留空表示不限。指定讲座名称会优先于类别和校区条件，仍检查类型和冲突。"
    );
    let f = &mut config.filter;
    f.titles = values("指定讲座完整名称：", &f.titles)?;
    f.categories = values("讲座类别：", &f.categories)?;
    f.campuses = values("校区：", &f.campuses)?;
    f.online = Confirm::new("包括线上讲座？")
        .with_default(f.online)
        .prompt()?;
    f.offline = Confirm::new("包括线下讲座？")
        .with_default(f.offline)
        .prompt()?;
    let value = Text::new("场次间缓冲分钟数（0 表示首尾相接允许）：")
        .with_initial_value(&f.buffer_minutes.to_string())
        .prompt()?;
    f.buffer_minutes = value.parse().context("缓冲时间必须是整数")?;
    ensure!(
        (0..=1440).contains(&f.buffer_minutes),
        "缓冲时间应为 0–1440 分钟"
    );
    config.network.system_proxy = Confirm::new("通过系统代理访问学校？通常选择否。")
        .with_default(config.network.system_proxy)
        .prompt()?;
    persist(ctx, config)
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

pub fn run(ctx: Ctx) -> Result<()> {
    println!("东南大学讲座预约 · Rust CLI");
    if !storage::persistence_available() {
        println!("当前平台仅在内存中保留账号和会话，每次启动需重新登录。");
    }
    let mut config = ctx.config.clone();
    let mode = loop {
        let mut actions = vec![
            "查询并选择讲座预约",
            "只读查询讲座",
            "修改筛选与网络偏好",
            "配置 OCR 文件",
        ];
        if storage::persistence_available() {
            actions.push("更换账号");
        }
        actions.push("退出");
        let action = Select::new("本次操作：", actions).prompt()?;
        match action {
            "修改筛选与网络偏好" => preferences(&ctx, &mut config)?,
            "配置 OCR 文件" => paths(&ctx, &mut config)?,
            "更换账号" => {
                credentials(&ctx, true)?;
                let session = ctx.store.session_path();
                if session.exists() {
                    std::fs::remove_file(session)?;
                }
            }
            "退出" => return Ok(()),
            other => break other,
        }
    };
    if mode == "查询并选择讲座预约"
        && Confirm::new("修改上次的筛选偏好？")
            .with_default(false)
            .prompt()?
    {
        preferences(&ctx, &mut config)?;
    }
    let preferences = config.filter.preferences();
    let buffer_minutes = config.filter.buffer_minutes;
    let client = open_client(&ctx, config.network.system_proxy)?;
    let mut session = Session::new(&ctx, client, None);
    println!("正在验证登录会话并读取讲座……");
    let mut listing = session.read(|c| c.lectures())?;
    let mut booked = session.read(|c| c.bookings())?;
    session.client.save_session()?;
    println!(
        "当前 {} 场讲座，{} 条已有预约记录。",
        listing.lectures.len(),
        booked.len()
    );
    super::output::print_lectures(&listing, &listing.lectures);
    if mode == "只读查询讲座" {
        return Ok(());
    }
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
                listing = session.read(|c| c.lectures())?;
                booked = session.read(|c| c.bookings())?;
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
        println!("当前没有符合筛选条件且可预约的讲座，本次运行结束。");
        return Ok(());
    }
    let selected = loop {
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
        let defaults: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter(|(_, l)| config.last_selected_ids.contains(&l.id))
            .map(|(i, _)| i)
            .collect();
        let choices =
            MultiSelect::new("选择本次预约的讲座（空格选择，回车继续）：", labels.clone())
                .with_default(&defaults)
                .prompt()?;
        let selected: Vec<_> = choices
            .iter()
            .filter_map(|s| labels.iter().position(|v| v == s))
            .map(|i| candidates[i].clone())
            .collect();
        if selected.is_empty() {
            println!("未选择讲座，本次运行结束。");
            return Ok(());
        }
        config.last_selected_ids = selected.iter().map(|l| l.id.clone()).collect();
        let conflicts = selected_conflicts(&selected, buffer_minutes)?;
        if conflicts.is_empty() {
            break selected;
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
    };
    persist(&ctx, &config)?;
    if !config.ocr.is_configured() {
        println!("预约需要配置本地 OCR 模型。");
        paths(&ctx, &mut config)?;
    }
    let mut ocr = Ocr::load(&config.ocr)?;
    if !Confirm::new(&format!("开始预约选中的 {} 场讲座？", selected.len()))
        .with_default(false)
        .prompt()?
    {
        return Ok(());
    }
    let credentials = session.credentials()?.clone();
    let mut backend = LiveBackend {
        ctx: &ctx,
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
    Ok(())
}
