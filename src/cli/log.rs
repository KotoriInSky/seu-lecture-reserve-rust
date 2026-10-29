//! `-v`/`-vv` and `--log-file`. Every message is redacted before output.
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

static LEVEL: AtomicU8 = AtomicU8::new(0);
static FILE: Mutex<Option<File>> = Mutex::new(None);
/// A log file larger than this is moved to `<name>.1` before appending.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// `level`: 0 normal, 1 verbose (`-v`), 2 debug (`-vv`).
pub fn init(level: u8, file: Option<&Path>) -> Result<()> {
    LEVEL.store(level.min(2), Ordering::SeqCst);
    if let Some(path) = file {
        if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
            let _ = std::fs::rename(path, crate::config::sibling(path, ".1"));
        }
        let handle = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .with_context(|| format!("无法打开日志文件 {}", path.display()))?;
        *FILE.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }
    Ok(())
}

fn emit(level: u8, message: &str) {
    let message = redact(message);
    if LEVEL.load(Ordering::SeqCst) >= level {
        eprintln!("· {message}");
    }
    if let Some(file) = FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let tag = if level >= 2 { "DEBUG" } else { "INFO" };
        let _ = writeln!(
            file,
            "{} {tag} {message}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f")
        );
    }
}

/// Step-level detail, shown with `-v`.
pub fn verbose(message: impl AsRef<str>) {
    emit(1, message.as_ref());
}

/// Timing and retry detail, shown with `-vv`.
pub fn debug(message: impl AsRef<str>) {
    emit(2, message.as_ref());
}

const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "cookie",
    "set-cookie",
    "mobileverifycode",
    "vcode",
    "ticket",
    "token",
    "jsessionid",
    "mod_auth_cas",
    "_weu",
    "card_number",
];

/// Mask values following secret-looking keys, e.g. `password=…`,
/// `"cookie": "…"`, `JSESSIONID=…`.
pub fn redact(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let key = SECRET_KEYS
            .iter()
            .find(|k| lower[i..].starts_with(*k) && text.is_char_boundary(i + k.len()));
        let Some(key) = key else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        };
        let mut j = i + key.len();
        out.push_str(&text[i..j]);
        // Separator such as `=`, `: `, `":"`.
        let sep_start = j;
        while j < bytes.len() && matches!(bytes[j], b'=' | b':' | b' ' | b'"' | b'\'') {
            j += 1;
        }
        if j == sep_start || !bytes[sep_start..j].iter().any(|b| matches!(b, b'=' | b':')) {
            i = j;
            continue;
        }
        out.push_str(&text[sep_start..j]);
        let value_start = j;
        // A quoted value runs to its closing quote, spaces included.
        let quote = bytes[sep_start..j]
            .iter()
            .rev()
            .find(|b| matches!(b, b'"' | b'\''))
            .filter(|_| matches!(bytes[j - 1], b'"' | b'\''))
            .copied();
        while j < bytes.len()
            && match quote {
                Some(q) => bytes[j] != q,
                None => !matches!(
                    bytes[j],
                    b'&' | b';' | b',' | b'"' | b'\'' | b' ' | b'}' | b'\n'
                ),
            }
        {
            j += 1;
        }
        if j > value_start {
            out.push_str("***");
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked_in_common_shapes() {
        assert_eq!(redact("password=hunter2&x=1"), "password=***&x=1");
        assert_eq!(
            redact(r#"{"card_number":"2201","password":"p w"}"#),
            r#"{"card_number":"***","password":"***"}"#
        );
        assert_eq!(
            redact("Cookie: JSESSIONID=abc; _WEU=xyz"),
            "Cookie: ***; _WEU=***"
        );
        assert_eq!(redact("vcode=1234"), "vcode=***");
        assert_eq!(
            redact("查询讲座列表 #3 用时 120ms"),
            "查询讲座列表 #3 用时 120ms"
        );
        assert_eq!(redact("passwordless login"), "passwordless login");
    }
}
