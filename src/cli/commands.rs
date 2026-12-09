use super::exit::{CliError, ErrorKind};
use super::session::{Session, read_stdin_credentials};
use super::{ConfigCommand, Ctx, ListArgs, LoginArgs, output};
use crate::{
    auth::SessionExpired,
    config::{Config, sibling},
    domain::filter_lectures,
    storage,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

/// Reuse the session in `slot` unless the proxy setting changed.
pub fn session<'a>(
    ctx: &Ctx,
    slot: &'a mut Option<Session>,
    proxy: bool,
) -> Result<&'a mut Session> {
    if let Some(old) = slot.take_if(|s| s.proxy != proxy) {
        old.client.save_session()?;
    }
    if slot.is_none() {
        *slot = Some(Session::open(ctx, proxy)?);
    }
    let session = slot.as_mut().unwrap();
    session.begin();
    Ok(session)
}

pub fn login(ctx: &Ctx, args: &LoginArgs, slot: &mut Option<Session>) -> Result<()> {
    let proxy = ctx.config.network.system_proxy;
    if args.check {
        if !storage::persistence_available() {
            return Err(
                CliError::new(ErrorKind::Auth, "当前平台不保存会话，没有可检查的会话")
                    .hint("直接运行需要登录的命令，会在内存中登录")
                    .into(),
            );
        }
        if !ctx.store.session_path().exists() {
            return Err(CliError::new(ErrorKind::Auth, "尚未保存登录会话").into());
        }
        return match Session::open(ctx, proxy)?.client.lectures() {
            Ok(_) => report(ctx, "会话有效。", json!({"logged_in": true})),
            Err(e) if e.downcast_ref::<SessionExpired>().is_some() => {
                Err(CliError::new(ErrorKind::Auth, "登录会话已失效").into())
            }
            Err(e) => Err(e),
        };
    }
    if args.credentials_stdin {
        let mut session = Session::ephemeral(proxy, read_stdin_credentials()?)?;
        session.login(ctx)?;
        session.read(ctx, |c| c.lectures())?;
        *slot = Some(session);
        return report(
            ctx,
            "登录成功（仅内存会话，未写入任何文件）。",
            json!({"logged_in": true, "persisted": false}),
        );
    }
    // `login` always authenticates afresh; use `--check` to only test the session.
    let session = session(ctx, slot, proxy)?;
    ctx.info("正在登录统一认证……");
    session.login(ctx)?;
    session.read(ctx, |c| c.lectures())?;
    session.client.save_session()?;
    let persisted = storage::persistence_available();
    let message = if persisted {
        "登录成功，会话已加密保存。"
    } else {
        "登录成功；当前平台只在内存中保留会话。"
    };
    report(
        ctx,
        message,
        json!({"logged_in": true, "persisted": persisted}),
    )
}

fn report(ctx: &Ctx, message: &str, value: Value) -> Result<()> {
    if ctx.json {
        output::print_json(&value)
    } else {
        ctx.info(message);
        Ok(())
    }
}

pub fn logout(ctx: &Ctx, all: bool, slot: &mut Option<Session>) -> Result<()> {
    *slot = None;
    if !storage::persistence_available() {
        return report(
            ctx,
            "当前平台不在磁盘保存会话或凭据，无需登出。",
            json!({"removed": []}),
        );
    }
    let mut targets = vec![ctx.store.session_path()];
    if all {
        targets.push(ctx.store.credentials_path());
    }
    let mut removed = Vec::new();
    for path in targets {
        match std::fs::remove_file(&path) {
            Ok(()) => removed.push(path.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("无法删除 {}", path.display())),
        }
    }
    let message = match (removed.is_empty(), all) {
        (true, _) => "没有需要清除的本地数据。",
        (false, true) => "已清除会话与保存的凭据。",
        (false, false) => "已清除会话；保存的凭据保留（--all 可一并删除）。",
    };
    report(ctx, message, json!({ "removed": removed }))
}

pub fn list(ctx: &Ctx, args: &ListArgs, slot: &mut Option<Session>) -> Result<()> {
    let mut config = ctx.config.clone();
    args.filter.apply(&mut config);
    config.validate()?;
    if args.save {
        ctx.save(&config)?;
        ctx.info(format!("已把本次筛选写回 {}", ctx.store.file.display()));
    }
    let session = session(ctx, slot, config.network.system_proxy)?;
    ctx.info("正在读取讲座……");
    let listing = session.read(ctx, |c| c.lectures())?;
    let booked = session.read(ctx, |c| c.bookings())?;
    super::log::verbose(format!(
        "读取到 {} 场讲座、{} 条预约记录；服务器时间 {}",
        listing.lectures.len(),
        booked.len(),
        listing.server_time.format("%H:%M:%S")
    ));
    session.client.save_session()?;
    let shown = if args.candidates {
        filter_lectures(
            &listing.lectures,
            &config.filter.preferences(),
            &booked,
            config.filter.buffer_minutes,
        )?
    } else {
        listing.lectures.clone()
    };
    if ctx.json {
        output::print_json(&output::listing_json(
            &listing,
            &shown,
            &booked,
            chrono::Local::now().fixed_offset(),
        ))?;
    } else {
        ctx.info(format!(
            "当前 {} 场讲座，{} 条已有预约记录{}。",
            listing.lectures.len(),
            booked.len(),
            if args.candidates {
                format!("，{} 场符合筛选且可预约", shown.len())
            } else {
                String::new()
            }
        ));
        output::print_lectures(&listing, &shown);
    }
    if args.candidates && shown.is_empty() {
        return Err(
            CliError::new(ErrorKind::NoCandidates, "没有符合筛选条件且可预约的讲座").into(),
        );
    }
    Ok(())
}

fn show_value(ctx: &Ctx, key: &str, value: &Value) -> Result<()> {
    if ctx.json {
        output::print_json(&json!({ "key": key, "value": value }))
    } else {
        match value {
            Value::String(s) => println!("{s}"),
            other => println!("{other}"),
        }
        Ok(())
    }
}

fn check_ocr_path(key: &str, config: &Config) -> Result<()> {
    if let Some(Value::String(path)) = (key.starts_with("ocr.") && key != "ocr.engine")
        .then(|| config.get(key))
        .transpose()?
    {
        ensure!(
            path.is_empty() || std::path::Path::new(&path).is_file(),
            "文件不存在：{path}（--force 可跳过检查）"
        );
    }
    Ok(())
}

pub fn config(ctx: &Ctx, command: ConfigCommand) -> Result<()> {
    match command {
        ConfigCommand::Path => {
            let value = json!({
                "config_file": ctx.store.file.display().to_string(),
                "data_dir": ctx.store.dir.display().to_string(),
                "exists": ctx.store.file.exists(),
                "legacy_pending": ctx.store.pending_migration(),
            });
            if ctx.json {
                return output::print_json(&value);
            }
            println!("配置文件：{}", ctx.store.file.display());
            println!("数据目录：{}", ctx.store.dir.display());
            if !ctx.store.file.exists() {
                println!("（配置文件尚未创建，当前使用默认值）");
            }
            if ctx.store.pending_migration() {
                println!("检测到旧 preferences.toml，可运行 config migrate 迁移。");
            }
            Ok(())
        }
        ConfigCommand::Show => output::print_json(&serde_json::to_value(&ctx.config)?),
        ConfigCommand::Get { key } => {
            let value = ctx.config.get(&key)?;
            show_value(ctx, &key, &value)
        }
        ConfigCommand::Set {
            key,
            value,
            push,
            remove,
            clear,
            force,
        } => {
            let mut config = ctx.config.clone();
            let list_edit = clear || !push.is_empty() || !remove.is_empty();
            match value {
                Some(_) if list_edit => bail!("VALUE 不能与 --push/--remove/--clear 同时使用"),
                Some(v) => config.set(&key, &v)?,
                None if list_edit => config.edit_list(&key, clear, &push, &remove)?,
                None => bail!("缺少 VALUE；列表键可使用 --push/--remove/--clear"),
            }
            if !force {
                check_ocr_path(&key, &config)?;
            }
            ctx.save(&config)?;
            let value = config.get(&key)?;
            if ctx.json {
                return show_value(ctx, &key, &value);
            }
            ctx.info(format!("已设置 {key} = {value}"));
            Ok(())
        }
        ConfigCommand::Unset { key } => {
            let mut config = ctx.config.clone();
            config.unset(&key)?;
            ctx.save(&config)?;
            ctx.info(format!("已恢复 {key} 的默认值"));
            Ok(())
        }
        ConfigCommand::Edit => edit(ctx),
        ConfigCommand::Init { force } => {
            ensure!(
                force || !ctx.store.file.exists(),
                "配置文件已存在：{}（--force 覆盖）",
                ctx.store.file.display()
            );
            ctx.store.write(&Config::default())?;
            ctx.info(format!("已写入默认配置：{}", ctx.store.file.display()));
            if ctx.store.legacy_path().exists() && !ctx.store.profile {
                ctx.info("旧 preferences.toml 未迁移；如需导入，运行 config migrate --force。");
            }
            Ok(())
        }
        ConfigCommand::Reset { key, all, force } => {
            let mut config = ctx.config.clone();
            if let Some(key) = key {
                config.unset(&key)?;
            } else {
                debug_assert!(all);
                if !force {
                    ctx.require_input("恢复全部默认配置的确认")?;
                    use super::prompt::{Prompt, Step, Terminal};
                    if Terminal.confirm("把全部配置恢复为默认值？", false)? != Step::Next(true)
                    {
                        return Err(CliError::new(ErrorKind::Cancelled, "已取消").into());
                    }
                }
                config = Config {
                    last_selected_ids: config.last_selected_ids,
                    ..Config::default()
                };
            }
            ctx.save(&config)?;
            ctx.info("已恢复默认值。");
            Ok(())
        }
        ConfigCommand::Migrate {
            from,
            dry_run,
            force,
        } => {
            let from = from.unwrap_or_else(|| ctx.store.legacy_path());
            ensure!(from.exists(), "找不到旧配置：{}", from.display());
            ensure!(
                dry_run || force || !ctx.store.file.exists(),
                "{} 已存在（--force 覆盖）",
                ctx.store.file.display()
            );
            let config = ctx.store.migrate(&from, dry_run)?;
            if dry_run || ctx.json {
                output::print_json(&serde_json::to_value(&config)?)?;
            }
            if !dry_run {
                ctx.info(format!(
                    "已迁移到 {}，旧文件备份为 {}。",
                    ctx.store.file.display(),
                    sibling(&from, ".bak").display()
                ));
            }
            Ok(())
        }
    }
}

fn edit(ctx: &Ctx) -> Result<()> {
    ctx.require_input("编辑配置")?;
    if !ctx.writable || !ctx.store.file.exists() {
        ctx.save(&ctx.config)?;
    }
    let original = std::fs::read(&ctx.store.file)?;
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| if cfg!(windows) { "notepad" } else { "vi" }.into());
    let mut parts = editor.split_whitespace();
    let program = parts.next().context("编辑器命令为空")?;
    let status = std::process::Command::new(program)
        .args(parts)
        .arg(&ctx.store.file)
        .status()
        .with_context(|| format!("无法启动编辑器 {program}"))?;
    ensure!(status.success(), "编辑器异常退出：{status}");
    let text = std::fs::read_to_string(&ctx.store.file)?;
    if let Err(e) = Config::from_json(&text) {
        std::fs::write(&ctx.store.file, original)?;
        return Err(e.context("编辑后的配置无效，已恢复编辑前的内容"));
    }
    ctx.info("配置已保存并通过校验。");
    Ok(())
}
