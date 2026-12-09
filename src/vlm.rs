//! Captcha recognition through an OpenAI-compatible Chat Completions API.
//!
//! Settings come only from the environment and `.env` files, never from
//! `config.json`; the program reads `.env` but never writes it. Only the
//! captcha image and a fixed prompt are sent — no account data, cookies or
//! lecture information. The reply is validated exactly like local OCR:
//! four ASCII digits after trimming whitespace, with no extraction or repair.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

pub const ENV_API_KEY: &str = "OPENAI_API_KEY";
pub const ENV_BASE_URL: &str = "OPENAI_BASE_URL";
pub const ENV_MODEL: &str = "SEU_VLM_MODEL";
pub const ENV_REASONING: &str = "SEU_VLM_REASONING_EFFORT";
pub const ENV_TIMEOUT: &str = "SEU_VLM_TIMEOUT";
pub const ENV_MAX_TOKENS: &str = "SEU_VLM_MAX_TOKENS";
/// Accepted names, first match wins: the usual OpenAI SDK names plus common
/// alternatives, so an existing `.env` works without renaming.
const BASE_URL_KEYS: &[&str] = &[ENV_BASE_URL, "OPENAI_API_BASE"];
const MODEL_KEYS: &[&str] = &[ENV_MODEL, "OPENAI_MODEL", "MODEL_NAME"];
const REASONING_KEYS: &[&str] = &[ENV_REASONING, "OPENAI_REASONING_EFFORT", "REASONING_EFFORT"];
const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const DEFAULT_TIMEOUT: u64 = 15;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

pub const SYSTEM_PROMPT: &str = "\
You are a CAPTCHA reader for a university lecture booking site.
Every image contains exactly 4 Arabic digits (0-9), read left to right. \
The digits may be distorted, rotated, overlapping, or crossed by noise lines and dots; \
ignore the noise and background.
Reply with the 4 digits only: no spaces, punctuation, quotes, words, or explanation. \
Keep leading zeros. Never reply with letters or with more or fewer than 4 characters. \
If a digit is unclear, give your single best guess.
Example reply: 0472";
pub const USER_PROMPT: &str = "Read the 4 digits in this CAPTCHA.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VlmSettings {
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub timeout: Duration,
    pub max_tokens: Option<u32>,
    /// Where the settings were read from, for `doctor` and `ocr path`.
    pub sources: Vec<String>,
}

impl VlmSettings {
    /// Process environment, then `./.env`, then `<data dir>/.env`;
    /// the first source that defines a variable wins.
    pub fn load(data_dir: &Path) -> Result<Self> {
        let mut vars = HashMap::new();
        let mut sources = Vec::new();
        for file in [data_dir.join(".env"), std::path::PathBuf::from(".env")] {
            if let Ok(text) = std::fs::read_to_string(&file) {
                vars.extend(parse_dotenv(&text));
                sources.push(file.display().to_string());
            }
        }
        let names = [ENV_API_KEY, ENV_TIMEOUT, ENV_MAX_TOKENS];
        for key in names
            .iter()
            .chain(BASE_URL_KEYS)
            .chain(MODEL_KEYS)
            .chain(REASONING_KEYS)
        {
            if let Ok(value) = std::env::var(key) {
                vars.insert((*key).to_owned(), value);
            }
        }
        sources.reverse();
        sources.insert(0, "环境变量".into());
        let mut settings = Self::from_vars(&vars)?;
        settings.sources = sources;
        Ok(settings)
    }

    pub fn from_vars(vars: &HashMap<String, String>) -> Result<Self> {
        let get = |k: &str| vars.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
        let first = |keys: &[&str]| keys.iter().find_map(|k| get(k));
        // Accept either the API base or the full endpoint people often paste.
        let base_url = first(BASE_URL_KEYS).unwrap_or(DEFAULT_BASE_URL);
        let base_url = base_url.trim_end_matches('/');
        let base_url = base_url
            .strip_suffix("/chat/completions")
            .unwrap_or(base_url)
            .trim_end_matches('/')
            .to_owned();
        let url =
            url::Url::parse(&base_url).with_context(|| format!("{ENV_BASE_URL} 不是有效网址"))?;
        let local = matches!(
            url.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
        );
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && local),
            "{ENV_BASE_URL} 必须是 https 地址（本机服务可用 http://localhost）"
        );
        let model = first(MODEL_KEYS)
            .with_context(|| format!("未设置模型名（在 .env 中写 {}）", MODEL_KEYS.join(" 或 ")))?
            .to_owned();
        let reasoning_effort = first(REASONING_KEYS).map(str::to_ascii_lowercase);
        // Levels differ by provider (none/minimal/low/medium/high/xhigh/max…);
        // pass the value through and let the API reject what it does not support.
        if let Some(effort) = &reasoning_effort {
            ensure!(
                effort.len() <= 20
                    && effort
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "推理强度只能包含字母、数字、- 和 _（例如 low、high、max）"
            );
        }
        let timeout = match get(ENV_TIMEOUT) {
            None => DEFAULT_TIMEOUT,
            Some(t) => t
                .parse::<u64>()
                .ok()
                .filter(|t| (2..=60).contains(t))
                .with_context(|| format!("{ENV_TIMEOUT} 应为 2–60 之间的秒数"))?,
        };
        let max_tokens = get(ENV_MAX_TOKENS)
            .map(|t| {
                t.parse::<u32>()
                    .ok()
                    .filter(|t| *t > 0)
                    .with_context(|| format!("{ENV_MAX_TOKENS} 应为正整数"))
            })
            .transpose()?;
        Ok(Self {
            base_url,
            api_key: get(ENV_API_KEY).map(str::to_owned),
            model,
            reasoning_effort,
            timeout: Duration::from_secs(timeout),
            max_tokens,
            sources: vec![],
        })
    }

    pub fn host(&self) -> String {
        url::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    /// One-line summary without the key.
    pub fn summary(&self) -> String {
        format!(
            "{} · 模型 {} · 推理强度 {} · 超时 {} 秒 · API Key {}",
            self.host(),
            self.model,
            self.reasoning_effort.as_deref().unwrap_or("默认"),
            self.timeout.as_secs(),
            if self.api_key.is_some() {
                "已设置"
            } else {
                "未设置"
            }
        )
    }
}

/// Minimal `.env` parser: `KEY=VALUE` lines, optional `export `, `#` comments,
/// single or double quotes around the value. No interpolation.
pub fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (key, value) = line.split_once('=')?;
            let key = key.trim();
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let value = value.trim();
            let value = if let Some(inner) = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            {
                inner.to_owned()
            } else {
                // Unquoted: drop a trailing ` # comment`.
                value.split(" #").next().unwrap_or("").trim().to_owned()
            };
            Some((key.to_owned(), value))
        })
        .collect()
}

fn image_mime(bytes: &[u8]) -> Result<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok("image/png")
    } else {
        bail!("验证码图片不是 JPEG 或 PNG")
    }
}

pub fn build_request(settings: &VlmSettings, image: &[u8]) -> Result<Value> {
    ensure!(
        !image.is_empty() && image.len() <= MAX_IMAGE_BYTES,
        "验证码图片大小应在 1 字节到 8 MiB 之间"
    );
    let url = format!(
        "data:{};base64,{}",
        image_mime(image)?,
        STANDARD.encode(image)
    );
    let mut body = json!({
        "model": settings.model,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": [
                {"type": "text", "text": USER_PROMPT},
                {"type": "image_url", "image_url": {"url": url}}
            ]}
        ]
    });
    if let Some(effort) = &settings.reasoning_effort {
        body["reasoning_effort"] = json!(effort);
    }
    if let Some(max) = settings.max_tokens {
        body["max_tokens"] = json!(max);
    }
    Ok(body)
}

/// The assistant text, unvalidated. Accepts a string or an array of text parts.
pub fn parse_response(body: &Value) -> Result<String> {
    let message = body
        .pointer("/choices/0/message")
        .context("接口回复缺少 choices[0].message")?;
    if let Some(refusal) = message.get("refusal").and_then(Value::as_str) {
        bail!("模型拒绝识别：{}", truncate(refusal));
    }
    match message.get("content") {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Array(parts)) => Ok(parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect()),
        _ => {
            let reason = body
                .pointer("/choices/0/finish_reason")
                .and_then(Value::as_str)
                .unwrap_or("未知");
            bail!("接口回复没有文本内容（finish_reason={reason}）")
        }
    }
}

fn truncate(text: &str) -> String {
    text.chars().take(80).collect()
}

pub struct VlmOcr {
    settings: VlmSettings,
    client: reqwest::blocking::Client,
}

impl VlmOcr {
    pub fn new(settings: VlmSettings, use_system_proxy: bool) -> Result<Self> {
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(settings.timeout)
            .redirect(reqwest::redirect::Policy::none());
        if !use_system_proxy {
            builder = builder.no_proxy();
        }
        Ok(Self {
            client: builder.build()?,
            settings,
        })
    }

    pub fn settings(&self) -> &VlmSettings {
        &self.settings
    }

    pub fn recognize_raw(&mut self, image: &[u8]) -> Result<String> {
        let body = build_request(&self.settings, image)?;
        let host = self.settings.host();
        let mut request = self
            .client
            .post(format!("{}/chat/completions", self.settings.base_url))
            .json(&body);
        if let Some(key) = &self.settings.api_key {
            request = request.bearer_auth(key);
        }
        let response = request.send().map_err(|e| {
            let kind = if e.is_timeout() {
                "超时"
            } else {
                "连接失败"
            };
            anyhow::anyhow!("VLM 接口{kind}（{host}）")
        })?;
        let status = response.status();
        if !status.is_success() {
            let hint = match status.as_u16() {
                401 | 403 => "，请检查 OPENAI_API_KEY",
                404 => "，请检查 OPENAI_BASE_URL 与 SEU_VLM_MODEL",
                429 => "，请求过多或额度不足",
                _ => "",
            };
            bail!("VLM 接口返回 HTTP {}（{host}）{hint}", status.as_u16());
        }
        let body: Value = response
            .json()
            .map_err(|_| anyhow::anyhow!("VLM 接口回复不是 JSON（{host}）"))?;
        parse_response(&body)
    }

    pub fn recognize(&mut self, image: &[u8]) -> Result<String> {
        crate::ocr::validate_prediction(self.recognize_raw(image)?.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(items: &[(&str, &str)]) -> HashMap<String, String> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
    const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    #[test]
    fn dotenv_handles_comments_quotes_and_export() {
        let parsed = parse_dotenv(
            "# comment\n\nexport OPENAI_API_KEY=\"sk-a#b\"\nSEU_VLM_MODEL = gpt-x # note\n\
             OPENAI_BASE_URL='https://h/v1'\nbad line\n1-BAD=x\n",
        );
        assert_eq!(
            parsed,
            vec![
                ("OPENAI_API_KEY".into(), "sk-a#b".into()),
                ("SEU_VLM_MODEL".into(), "gpt-x".into()),
                ("OPENAI_BASE_URL".into(), "https://h/v1".into()),
            ]
        );
    }

    #[test]
    fn settings_defaults_and_validation() {
        let s = VlmSettings::from_vars(&vars(&[("SEU_VLM_MODEL", "m")])).unwrap();
        assert_eq!(s.base_url, "https://api.openai.com/v1");
        assert_eq!(s.timeout, Duration::from_secs(15));
        assert!(s.api_key.is_none() && s.reasoning_effort.is_none() && s.max_tokens.is_none());
        assert!(!s.summary().contains("sk-"));

        let s = VlmSettings::from_vars(&vars(&[
            ("SEU_VLM_MODEL", "m"),
            ("OPENAI_BASE_URL", "http://localhost:11434/v1/"),
            ("SEU_VLM_REASONING_EFFORT", "LOW"),
            ("SEU_VLM_TIMEOUT", "30"),
            ("SEU_VLM_MAX_TOKENS", "64"),
        ]))
        .unwrap();
        assert_eq!(s.base_url, "http://localhost:11434/v1");
        for full in [
            "https://api.example.com/v1/chat/completions",
            "https://api.example.com/v1/chat/completions/",
        ] {
            let s = VlmSettings::from_vars(&vars(&[
                ("SEU_VLM_MODEL", "m"),
                ("OPENAI_BASE_URL", full),
                ("SEU_VLM_REASONING_EFFORT", "max"),
            ]))
            .unwrap();
            assert_eq!(s.base_url, "https://api.example.com/v1");
            assert_eq!(s.reasoning_effort.as_deref(), Some("max"));
        }
        assert_eq!(s.reasoning_effort.as_deref(), Some("low"));
        assert_eq!((s.timeout.as_secs(), s.max_tokens), (30, Some(64)));

        for bad in [
            vec![],
            vec![
                ("SEU_VLM_MODEL", "m"),
                ("OPENAI_BASE_URL", "http://example.com/v1"),
            ],
            vec![
                ("SEU_VLM_MODEL", "m"),
                ("SEU_VLM_REASONING_EFFORT", "low high"),
            ],
            vec![("SEU_VLM_MODEL", "m"), ("SEU_VLM_TIMEOUT", "1")],
            vec![("SEU_VLM_MODEL", "m"), ("SEU_VLM_MAX_TOKENS", "0")],
        ] {
            assert!(VlmSettings::from_vars(&vars(&bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn common_openai_names_are_accepted() {
        let s = VlmSettings::from_vars(&vars(&[
            ("OPENAI_API_BASE", "https://example.com/v1"),
            ("MODEL_NAME", "m1"),
            ("REASONING_EFFORT", "minimal"),
        ]))
        .unwrap();
        assert_eq!(
            (
                s.base_url.as_str(),
                s.model.as_str(),
                s.reasoning_effort.as_deref()
            ),
            ("https://example.com/v1", "m1", Some("minimal"))
        );
        // The project-specific name wins over the generic ones.
        let s = VlmSettings::from_vars(&vars(&[
            ("MODEL_NAME", "generic"),
            ("OPENAI_MODEL", "openai"),
            ("SEU_VLM_MODEL", "specific"),
        ]))
        .unwrap();
        assert_eq!(s.model, "specific");
        let s =
            VlmSettings::from_vars(&vars(&[("OPENAI_MODEL", "o"), ("MODEL_NAME", "g")])).unwrap();
        assert_eq!(s.model, "o");
    }

    #[test]
    fn request_carries_image_prompt_and_optional_fields() {
        let mut s = VlmSettings::from_vars(&vars(&[("SEU_VLM_MODEL", "m")])).unwrap();
        let body = build_request(&s, JPEG).unwrap();
        assert_eq!(body["model"], "m");
        assert_eq!(body["messages"][0]["content"], SYSTEM_PROMPT);
        let url = body["messages"][1]["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,"));
        assert!(body.get("reasoning_effort").is_none() && body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());

        s.reasoning_effort = Some("minimal".into());
        s.max_tokens = Some(16);
        let body = build_request(&s, b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert_eq!(body["reasoning_effort"], "minimal");
        assert_eq!(body["max_tokens"], 16);
        assert!(body.to_string().contains("data:image/png;base64,"));

        assert!(build_request(&s, b"GIF89a").is_err());
        assert!(build_request(&s, b"").is_err());
    }

    #[test]
    fn responses_are_parsed_then_strictly_validated() {
        let reply = |content: Value| json!({"choices": [{"message": {"content": content}, "finish_reason": "stop"}]});
        let check = |body: Value| {
            parse_response(&body).and_then(|t| crate::ocr::validate_prediction(t.trim().to_owned()))
        };
        assert_eq!(check(reply(json!("0472"))).unwrap(), "0472");
        assert_eq!(check(reply(json!(" 0472\n"))).unwrap(), "0472");
        assert_eq!(
            check(reply(json!([{"type": "text", "text": "0472"}]))).unwrap(),
            "0472"
        );
        for bad in [
            "0472.",
            "答案是0472",
            "472",
            "04721",
            "０４７２",
            "04 72",
            "",
        ] {
            assert!(check(reply(json!(bad))).is_err(), "{bad:?}");
        }
        assert!(check(reply(Value::Null)).is_err());
        assert!(check(json!({"choices": []})).is_err());
        assert!(
            check(json!({"choices": [{"message": {"content": null, "refusal": "no"}}]})).is_err()
        );
    }
}
