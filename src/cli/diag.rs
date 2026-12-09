//! `ocr` and `doctor`: local checks, plus one optional read-only network probe.
use super::exit::{CliError, ErrorKind};
use super::session::Session;
use super::{Ctx, OcrCommand, output};
use crate::{
    auth::{EntryProbe, SessionExpired, probe_entry},
    config::{Credentials, OcrEngine, OcrPaths},
    ocr::Ocr,
    storage,
    vlm::{VlmOcr, VlmSettings},
};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::json;

fn paths_json(paths: &OcrPaths) -> serde_json::Value {
    let entry =
        |p: &std::path::Path| json!({"path": p.display().to_string(), "exists": p.is_file()});
    json!({
        "model": entry(&paths.model),
        "charset": entry(&paths.dictionary),
        "runtime": entry(&paths.runtime),
    })
}

pub fn ocr(ctx: &Ctx, command: OcrCommand) -> Result<()> {
    let paths = &ctx.config.ocr;
    if paths.engine == OcrEngine::Vlm {
        return ocr_vlm(ctx, command);
    }
    match command {
        OcrCommand::Path => {
            if ctx.json {
                return output::print_json(&paths_json(paths));
            }
            for (name, p) in [
                ("模型   ocr.model  ", &paths.model),
                ("字符表 ocr.charset", &paths.dictionary),
                ("运行库 ocr.runtime", &paths.runtime),
            ] {
                let state = if p.as_os_str().is_empty() {
                    "未配置"
                } else if p.is_file() {
                    "存在"
                } else {
                    "不存在"
                };
                println!("{name}  [{state}] {}", p.display());
            }
            Ok(())
        }
        OcrCommand::Check => {
            require_configured(paths)?;
            Ocr::load(paths).context("OCR 加载失败")?;
            if ctx.json {
                output::print_json(&json!({"ok": true, "paths": paths_json(paths)}))
            } else {
                println!("OCR 加载成功：模型、字符表与 ONNX Runtime 均可用。");
                Ok(())
            }
        }
        OcrCommand::Test { image } => {
            require_configured(paths)?;
            let bytes = std::fs::read(&image)
                .with_context(|| format!("无法读取图片 {}", image.display()))?;
            let mut ocr = Ocr::load(paths).context("OCR 加载失败")?;
            let raw = ocr.recognize_raw(&bytes)?;
            let accepted = raw.len() == 4 && raw.bytes().all(|b| b.is_ascii_digit());
            if ctx.json {
                output::print_json(&json!({"raw": raw, "accepted": accepted}))?;
            } else if accepted {
                println!("识别结果：{raw}（四位数字，提交时会使用）");
            } else {
                println!("识别结果：{raw:?}（不是四位数字，提交时会刷新验证码重试）");
            }
            Ok(())
        }
    }
}

/// `ocr` subcommands for the VLM engine. Only `test` touches the network.
fn ocr_vlm(ctx: &Ctx, command: OcrCommand) -> Result<()> {
    let settings = VlmSettings::load(&ctx.store.dir).map_err(|e| {
        CliError::new(ErrorKind::Usage, format!("VLM 配置不完整：{e:#}"))
            .hint("在数据目录或当前目录的 .env 中设置 SEU_VLM_MODEL、OPENAI_API_KEY 等")
    })?;
    match command {
        OcrCommand::Path | OcrCommand::Check => {
            if ctx.json {
                return output::print_json(&json!({
                    "engine": "vlm",
                    "host": settings.host(),
                    "model": settings.model,
                    "reasoning_effort": settings.reasoning_effort,
                    "timeout_seconds": settings.timeout.as_secs(),
                    "api_key": settings.api_key.is_some(),
                    "sources": settings.sources,
                }));
            }
            println!("识别方式  VLM 接口（ocr.engine = vlm）");
            println!("配置      {}", settings.summary());
            println!("读取来源  {}", settings.sources.join(" > "));
            let local = matches!(
                settings.host().as_str(),
                "localhost" | "127.0.0.1" | "[::1]"
            );
            if settings.api_key.is_none() && !local {
                println!("注意：未设置 OPENAI_API_KEY，远程接口通常会返回 HTTP 401。");
            }
            if matches!(command, OcrCommand::Check) {
                println!(
                    "配置完整；未联网。实际识别请用 ocr test --image <图片>（会把图片发到接口）。"
                );
            }
            Ok(())
        }
        OcrCommand::Test { image } => {
            let bytes = std::fs::read(&image)
                .with_context(|| format!("无法读取图片 {}", image.display()))?;
            let mut vlm = VlmOcr::new(settings, ctx.config.network.system_proxy)?;
            let started = std::time::Instant::now();
            let raw = vlm.recognize_raw(&bytes)?;
            let elapsed = started.elapsed().as_millis();
            let trimmed = raw.trim();
            let accepted = trimmed.len() == 4 && trimmed.bytes().all(|b| b.is_ascii_digit());
            if ctx.json {
                output::print_json(
                    &json!({"raw": raw, "accepted": accepted, "elapsed_ms": elapsed}),
                )?;
            } else if accepted {
                println!("识别结果：{trimmed}（四位数字，提交时会使用；耗时 {elapsed} ms）");
            } else {
                println!(
                    "识别结果：{raw:?}（不是四位数字，提交时会刷新验证码重试；耗时 {elapsed} ms）"
                );
            }
            Ok(())
        }
    }
}

fn require_configured(paths: &OcrPaths) -> Result<()> {
    if paths.is_configured() {
        Ok(())
    } else {
        Err(CliError::new(ErrorKind::Usage, "OCR 尚未配置")
            .hint("运行 config set ocr.model/ocr.charset/ocr.runtime，或在交互模式中输入 /ocr")
            .into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub level: Level,
    pub detail: String,
    pub hint: Option<String>,
}
fn check(name: &'static str, level: Level, detail: impl Into<String>) -> Check {
    Check {
        name,
        level,
        detail: detail.into(),
        hint: None,
    }
}
impl Check {
    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}

fn local_checks(ctx: &Ctx) -> Vec<Check> {
    let mut checks = Vec::new();
    let probe = ctx.store.dir.join(".doctor-probe");
    checks.push(
        match std::fs::write(&probe, b"ok").and_then(|()| std::fs::remove_file(&probe)) {
            Ok(()) => check("数据目录", Level::Ok, ctx.store.dir.display().to_string()),
            Err(e) => check(
                "数据目录",
                Level::Fail,
                format!("{}：{e}", ctx.store.dir.display()),
            )
            .hint("检查目录权限，或用 --data-dir 指定其他目录"),
        },
    );
    checks.push(if !ctx.writable {
        check(
            "配置",
            Level::Warn,
            "旧 preferences.toml 尚未迁移，本次只读使用",
        )
        .hint("运行 config migrate")
    } else if ctx.store.file.exists() {
        check("配置", Level::Ok, ctx.store.file.display().to_string())
    } else {
        check("配置", Level::Ok, "尚未创建配置文件，使用默认值")
    });
    if storage::persistence_available() {
        let round_trip = storage::seal(b"doctor").and_then(|s| storage::open(&s));
        checks.push(match round_trip {
            Ok(v) if v == b"doctor" => check("加密存储", Level::Ok, "Windows DPAPI 可用"),
            _ => check("加密存储", Level::Fail, "Windows DPAPI 加解密失败"),
        });
        let path = ctx.store.credentials_path();
        checks.push(match storage::load_secret::<Credentials>(&path) {
            Ok(Some(_)) => check("凭据", Level::Ok, "已保存，可解密（不显示内容）"),
            Ok(None) => check("凭据", Level::Warn, "未保存").hint("运行 login"),
            Err(_) => check("凭据", Level::Fail, "无法解密").hint("运行 logout --all 后重新 login"),
        });
        let session = ctx.store.session_path();
        checks.push(if !session.exists() {
            check("会话", Level::Warn, "未保存").hint("运行 login")
        } else if crate::auth::SchoolClient::new(session, false).is_ok() {
            check("会话", Level::Ok, "已保存，可读取（是否过期需 --network）")
        } else {
            check(
                "会话",
                Level::Warn,
                "无法读取，下次使用时会自动改名并重新登录",
            )
        });
    } else {
        checks.push(check(
            "加密存储",
            Level::Ok,
            "当前平台只在内存中保留凭据与会话",
        ));
    }
    let ocr = &ctx.config.ocr;
    checks.push(if ocr.engine == OcrEngine::Vlm {
        match VlmSettings::load(&ctx.store.dir) {
            Ok(s) => check(
                "OCR",
                Level::Ok,
                format!("VLM 接口：{}（未联网检查）", s.summary()),
            ),
            Err(e) => check("OCR", Level::Fail, format!("VLM 配置不完整：{e:#}"))
                .hint("在 .env 中设置 SEU_VLM_MODEL、OPENAI_API_KEY 等"),
        }
    } else if !ocr.is_configured() {
        check("OCR", Level::Warn, "未配置（只读查询不需要）").hint("交互模式中输入 /ocr")
    } else {
        match Ocr::load(ocr) {
            Ok(_) => check("OCR", Level::Ok, "模型、字符表与运行库加载成功"),
            Err(e) => check("OCR", Level::Fail, format!("{e:#}")).hint("运行 ocr path 查看路径"),
        }
    });
    let env: Vec<_> = ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"]
        .into_iter()
        .filter(|k| std::env::var_os(k).is_some() || std::env::var_os(k.to_lowercase()).is_some())
        .collect();
    checks.push(check(
        "代理",
        Level::Ok,
        format!(
            "network.system_proxy={}；环境代理变量：{}",
            ctx.config.network.system_proxy,
            if env.is_empty() {
                "无".to_owned()
            } else {
                env.join("、")
            }
        ),
    ));
    checks
}

fn network_checks(ctx: &Ctx) -> Vec<Check> {
    let proxy = ctx.config.network.system_proxy;
    let mut checks = vec![match probe_entry(proxy) {
        Ok(EntryProbe::Auth) => check(
            "学校入口",
            Level::Ok,
            "正常重定向到统一认证（可能经由 vpn.seu.edu.cn）",
        ),
        Ok(EntryProbe::Open) => check("学校入口", Level::Ok, "入口页可直接访问"),
        Ok(EntryProbe::Portal(host)) => {
            check("学校入口", Level::Fail, format!("被重定向到 {host}"))
                .hint("通常是网络门户、VPN 或代理拦截；校外先连学校 VPN，或切换 --proxy/--no-proxy")
        }
        Ok(EntryProbe::Unexpected(code)) => {
            check("学校入口", Level::Warn, format!("返回 HTTP {code}"))
        }
        Err(e) => {
            check("学校入口", Level::Fail, format!("{e:#}")).hint("检查网络连接；校外先连学校 VPN")
        }
    }];
    if storage::persistence_available() && ctx.store.session_path().exists() {
        let result = Session::open(ctx, proxy).and_then(|s| s.client.lectures().map(|_| ()));
        checks.push(match result {
            Ok(()) => check("会话有效性", Level::Ok, "已保存会话可用"),
            Err(e) if e.downcast_ref::<SessionExpired>().is_some() => {
                check("会话有效性", Level::Warn, "会话已过期").hint("运行 login")
            }
            Err(e) => check("会话有效性", Level::Fail, format!("{e:#}")),
        });
    }
    checks
}

pub fn doctor(ctx: &Ctx, network: bool) -> Result<()> {
    let mut checks = local_checks(ctx);
    if network {
        checks.extend(network_checks(ctx));
    }
    let failed = checks.iter().filter(|c| c.level == Level::Fail).count();
    if ctx.json {
        output::print_json(&json!({"ok": failed == 0, "checks": checks}))?;
    } else {
        for c in &checks {
            let mark = match c.level {
                Level::Ok => "✓",
                Level::Warn => "!",
                Level::Fail => "✗",
            };
            println!("{mark} {} — {}", c.name, c.detail);
            if let Some(hint) = &c.hint {
                println!("    → {hint}");
            }
        }
        if !network {
            println!("（未检查网络；加 --network 做一次只读探测）");
        }
    }
    if failed == 0 {
        return Ok(());
    }
    let kind = if checks
        .iter()
        .any(|c| c.level == Level::Fail && c.name == "学校入口")
    {
        ErrorKind::Network
    } else {
        ErrorKind::Usage
    };
    Err(CliError::new(kind, format!("自检发现 {failed} 项失败")).into())
}
