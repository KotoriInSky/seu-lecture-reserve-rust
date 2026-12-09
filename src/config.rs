use crate::domain::Preferences;
use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const CONFIG_VERSION: u32 = 1;
pub const CONFIG_FILE: &str = "config.json";
pub const LEGACY_FILE: &str = "preferences.toml";
/// Keys that `config set`/`unset` and `--save` must never touch.
pub const READ_ONLY_KEYS: &[&str] = &["version", "last_selected_ids"];

#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub card_number: String,
    pub password: String,
}

/// Captcha recognizer. `vlm` reads its settings from the environment and
/// `.env` files only; nothing about it (least of all the API key) is stored here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum OcrEngine {
    #[default]
    Onnx,
    Vlm,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrPaths {
    pub engine: OcrEngine,
    pub model: PathBuf,
    #[serde(rename = "charset")]
    pub dictionary: PathBuf,
    pub runtime: PathBuf,
}
impl OcrPaths {
    /// True when the ONNX paths are filled in (VLM settings live outside config).
    pub fn is_configured(&self) -> bool {
        [&self.model, &self.dictionary, &self.runtime]
            .iter()
            .all(|p| !p.as_os_str().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub titles: Vec<String>,
    pub categories: Vec<String>,
    pub campuses: Vec<String>,
    pub online: bool,
    pub offline: bool,
    pub buffer_minutes: i64,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            titles: vec![],
            categories: vec![],
            campuses: vec![],
            online: true,
            offline: true,
            buffer_minutes: 0,
        }
    }
}
impl Filter {
    pub fn preferences(&self) -> Preferences {
        Preferences {
            categories: self.categories.clone(),
            titles: self.titles.clone(),
            campuses: self.campuses.clone(),
            enable_online: self.online,
            enable_offline: self.offline,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Network {
    pub system_proxy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Booking {
    pub captcha_retries: u8,
    pub wait_open: bool,
    pub wait_timeout_seconds: u64,
    pub poll_interval_seconds: u64,
}
impl Default for Booking {
    fn default() -> Self {
        Self {
            captcha_retries: 2,
            wait_open: false,
            wait_timeout_seconds: 1800,
            poll_interval_seconds: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    #[default]
    Auto,
    Always,
    Never,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verbosity {
    Quiet,
    #[default]
    Normal,
    Verbose,
    Debug,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub color: Color,
    pub verbosity: Verbosity,
    pub log_file: Option<PathBuf>,
}

/// Single source of truth stored as `config.json`. Credentials never live here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub filter: Filter,
    pub network: Network,
    pub booking: Booking,
    pub ocr: OcrPaths,
    pub output: Output,
    /// Placeholder for the display theme; kept verbatim.
    pub ui: Map<String, Value>,
    pub last_selected_ids: Vec<String>,
    /// Unknown top-level fields are preserved across edits.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            filter: Filter::default(),
            network: Network::default(),
            booking: Booking::default(),
            ocr: OcrPaths::default(),
            output: Output::default(),
            ui: Map::new(),
            last_selected_ids: vec![],
            extra: Map::new(),
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == CONFIG_VERSION,
            "不支持的配置版本 {}（当前程序支持 {CONFIG_VERSION}）",
            self.version
        );
        ensure!(
            (0..=1440).contains(&self.filter.buffer_minutes),
            "filter.buffer_minutes 应在 0–1440 分钟之间"
        );
        ensure!(
            self.booking.captcha_retries <= 3,
            "booking.captcha_retries 应在 0–3 之间"
        );
        ensure!(
            self.booking.poll_interval_seconds >= 5,
            "booking.poll_interval_seconds 不能小于 5 秒"
        );
        ensure!(
            (1..=1800).contains(&self.booking.wait_timeout_seconds),
            "booking.wait_timeout_seconds 应在 1–1800 秒之间"
        );
        Ok(())
    }

    pub fn from_json(text: &str) -> Result<Self> {
        let config: Self = serde_json::from_str(text).context("配置文件不是有效的 JSON 配置")?;
        config.validate()?;
        Ok(config)
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)? + "\n")
    }

    /// Every settable leaf key, in dot notation.
    pub fn keys() -> Vec<String> {
        fn walk(prefix: &str, value: &Value, out: &mut Vec<String>) {
            match value {
                Value::Object(map) if !map.is_empty() => {
                    for (k, v) in map {
                        let key = if prefix.is_empty() {
                            k.clone()
                        } else {
                            format!("{prefix}.{k}")
                        };
                        walk(&key, v, out);
                    }
                }
                _ => out.push(prefix.to_owned()),
            }
        }
        let mut out = Vec::new();
        walk(
            "",
            &serde_json::to_value(Self::default()).unwrap(),
            &mut out,
        );
        out.retain(|k| !READ_ONLY_KEYS.contains(&k.as_str()) && k != "ui");
        out
    }

    pub fn get(&self, key: &str) -> Result<Value> {
        let root = serde_json::to_value(self)?;
        lookup(&root, key)
            .cloned()
            .with_context(|| format!("未知配置键：{key}"))
    }

    /// Parse `raw` according to the key's current type and store it.
    pub fn set(&mut self, key: &str, raw: &str) -> Result<()> {
        let template = settable(key)?;
        let value = parse_value(key, template.as_ref(), raw)?;
        self.replace(key, value)
    }

    pub fn unset(&mut self, key: &str) -> Result<()> {
        settable(key)?;
        let default = serde_json::to_value(Self::default())?;
        match lookup(&default, key) {
            Some(v) => self.replace(key, v.clone()),
            None => self.remove(key),
        }
    }

    pub fn edit_list(
        &mut self,
        key: &str,
        clear: bool,
        push: &[String],
        remove: &[String],
    ) -> Result<()> {
        let mut items = match self.get(key)? {
            Value::Array(items) => items,
            _ => bail!("{key} 不是列表，不能使用 --push/--remove/--clear"),
        };
        if clear {
            items.clear();
        }
        items.retain(|v| !remove.iter().any(|r| v.as_str() == Some(r)));
        for p in push {
            if !items.iter().any(|v| v.as_str() == Some(p)) {
                items.push(Value::String(p.clone()));
            }
        }
        self.replace(key, Value::Array(items))
    }

    fn replace(&mut self, key: &str, value: Value) -> Result<()> {
        let mut root = serde_json::to_value(&*self)?;
        let (parent, leaf) = parent_mut(&mut root, key)?;
        parent.insert(leaf.to_owned(), value);
        self.reload(root)
    }

    fn remove(&mut self, key: &str) -> Result<()> {
        let mut root = serde_json::to_value(&*self)?;
        let (parent, leaf) = parent_mut(&mut root, key)?;
        parent.remove(leaf);
        self.reload(root)
    }

    fn reload(&mut self, root: Value) -> Result<()> {
        let next: Self = serde_json::from_value(root).context("配置值类型不正确")?;
        next.validate()?;
        *self = next;
        Ok(())
    }
}

fn lookup<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(root, |v, part| v.get(part))
}

fn parent_mut<'a>(
    root: &'a mut Value,
    key: &'a str,
) -> Result<(&'a mut Map<String, Value>, &'a str)> {
    let (path, leaf) = key.rsplit_once('.').unwrap_or(("", key));
    let mut node = root;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        node = node
            .as_object_mut()
            .context("配置结构不正确")?
            .entry(part)
            .or_insert_with(|| Value::Object(Map::new()));
    }
    Ok((node.as_object_mut().context("配置结构不正确")?, leaf))
}

/// Returns the default value of a settable key; `None` for free-form `ui.*` keys.
fn settable(key: &str) -> Result<Option<Value>> {
    ensure!(
        !READ_ONLY_KEYS.contains(&key),
        "{key} 是内部状态，不能通过命令修改"
    );
    if let Some(rest) = key.strip_prefix("ui.") {
        ensure!(!rest.is_empty(), "未知配置键：{key}");
        return Ok(None);
    }
    ensure!(
        Config::keys().iter().any(|k| k == key),
        "未知配置键：{key}；可用键：{}",
        Config::keys().join(", ")
    );
    let default = serde_json::to_value(Config::default())?;
    Ok(lookup(&default, key).cloned())
}

fn parse_value(key: &str, template: Option<&Value>, raw: &str) -> Result<Value> {
    let raw = raw.trim();
    Ok(match template {
        Some(Value::Bool(_)) => Value::Bool(match raw {
            "true" | "yes" | "on" | "1" => true,
            "false" | "no" | "off" | "0" => false,
            _ => bail!("{key} 需要 true 或 false"),
        }),
        Some(Value::Number(_)) => {
            let n: i64 = raw.parse().with_context(|| format!("{key} 需要整数"))?;
            Value::from(n)
        }
        Some(Value::Array(_)) => match serde_json::from_str::<Value>(raw) {
            Ok(v @ Value::Array(_)) => v,
            _ => Value::Array(
                raw.split(['；', ';'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| Value::String(s.to_owned()))
                    .collect(),
            ),
        },
        Some(Value::Null) if raw == "null" || raw.is_empty() => Value::Null,
        None => serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned())),
        _ => Value::String(raw.trim_matches('"').to_owned()),
    })
}

/// The 1.x `preferences.toml` layout, read only for migration.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyConfig {
    preferences: Preferences,
    buffer_minutes: i64,
    use_system_proxy: bool,
    ocr: Option<LegacyOcr>,
    last_selected_ids: Vec<String>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyOcr {
    model: PathBuf,
    dictionary: PathBuf,
    runtime: PathBuf,
}

pub fn migrate_legacy(text: &str) -> Result<Config> {
    let legacy: LegacyConfig = toml::from_str(text).context("旧偏好配置格式不正确")?;
    let p = legacy.preferences;
    let config = Config {
        filter: Filter {
            titles: p.titles,
            categories: p.categories,
            campuses: p.campuses,
            online: p.enable_online,
            offline: p.enable_offline,
            buffer_minutes: legacy.buffer_minutes,
        },
        network: Network {
            system_proxy: legacy.use_system_proxy,
        },
        ocr: legacy
            .ocr
            .map(|o| OcrPaths {
                engine: OcrEngine::Onnx,
                model: o.model,
                dictionary: o.dictionary,
                runtime: o.runtime,
            })
            .unwrap_or_default(),
        last_selected_ids: legacy.last_selected_ids,
        ..Config::default()
    };
    config.validate()?;
    Ok(config)
}

/// Append a suffix to the file name, e.g. `config.json` → `config.json.bak`.
pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

fn platform_data_dir() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("cn", "SEU", "LectureReserve").context("无法确定本地配置目录")?;
    Ok(dirs.data_local_dir().to_path_buf())
}

pub fn data_dir() -> Result<PathBuf> {
    let path = platform_data_dir()?;
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// No file yet; built-in defaults.
    Defaults,
    File,
    /// `preferences.toml` was migrated during this load.
    Migrated,
    /// Migration was declined; the legacy file is used read-only.
    Legacy,
    /// The default file was corrupt and has been replaced with defaults.
    Recovered,
}

pub struct Loaded {
    pub config: Config,
    pub source: Source,
    pub notices: Vec<String>,
}
impl Loaded {
    pub fn writable(&self) -> bool {
        self.source != Source::Legacy
    }
}

/// Resolved locations of the data directory and the active config file.
#[derive(Debug, Clone)]
pub struct Store {
    pub dir: PathBuf,
    pub file: PathBuf,
    /// True when `--config`/`SEU_CONFIG` selected a profile file.
    pub profile: bool,
}

impl Store {
    pub fn resolve(data_dir: Option<PathBuf>, config: Option<PathBuf>) -> Result<Self> {
        let dir = match data_dir {
            Some(dir) => dir,
            None => platform_data_dir()?,
        };
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("无法创建数据目录 {}", dir.display()))?;
        let profile = config.is_some();
        let file = config.unwrap_or_else(|| dir.join(CONFIG_FILE));
        Ok(Self { dir, file, profile })
    }
    pub fn credentials_path(&self) -> PathBuf {
        self.dir.join("credentials.dpapi")
    }
    pub fn session_path(&self) -> PathBuf {
        self.dir.join("session.dpapi")
    }
    pub fn legacy_path(&self) -> PathBuf {
        self.dir.join(LEGACY_FILE)
    }
    /// Legacy migration only applies to the default file, never to profiles.
    pub fn pending_migration(&self) -> bool {
        !self.profile && !self.file.exists() && self.legacy_path().exists()
    }

    /// `approve` is asked only when a legacy file is waiting for migration.
    pub fn load(&self, approve: impl FnOnce() -> Result<bool>) -> Result<Loaded> {
        match std::fs::read_to_string(&self.file) {
            Ok(text) => match Config::from_json(&text) {
                Ok(config) => Ok(Loaded {
                    config,
                    source: Source::File,
                    notices: vec![],
                }),
                Err(e) if self.profile => {
                    Err(e).with_context(|| format!("配置文件 {} 无效", self.file.display()))
                }
                Err(e) => {
                    let invalid = sibling(&self.file, ".invalid");
                    std::fs::rename(&self.file, &invalid)?;
                    let config = Config::default();
                    self.write(&config)?;
                    Ok(Loaded {
                        config,
                        source: Source::Recovered,
                        notices: vec![format!(
                            "配置文件无效（{e:#}），已改名为 {} 并恢复默认值；可从 {} 恢复。",
                            invalid.display(),
                            sibling(&self.file, ".bak").display()
                        )],
                    })
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !self.pending_migration() {
                    return Ok(Loaded {
                        config: Config::default(),
                        source: Source::Defaults,
                        notices: vec![],
                    });
                }
                if approve()? {
                    let config = self.migrate(&self.legacy_path(), false)?;
                    Ok(Loaded {
                        config,
                        source: Source::Migrated,
                        notices: vec![format!(
                            "已把旧配置迁移到 {}，原文件备份为 {}。",
                            self.file.display(),
                            sibling(&self.legacy_path(), ".bak").display()
                        )],
                    })
                } else {
                    let text = std::fs::read_to_string(self.legacy_path())?;
                    Ok(Loaded {
                        config: migrate_legacy(&text)?,
                        source: Source::Legacy,
                        notices: vec![
                            "本次只读使用旧 preferences.toml；修改不会保存，下次启动会再次询问迁移。"
                                .into(),
                        ],
                    })
                }
            }
            Err(e) => Err(e).with_context(|| format!("读取配置失败：{}", self.file.display())),
        }
    }

    /// Convert a legacy TOML file. Without `dry_run`, writes the config and
    /// renames the legacy file to `.bak`; on any failure the legacy file is kept.
    pub fn migrate(&self, from: &Path, dry_run: bool) -> Result<Config> {
        let text = std::fs::read_to_string(from)
            .with_context(|| format!("读取旧配置失败：{}", from.display()))?;
        let config = migrate_legacy(&text)?;
        if !dry_run {
            self.write(&config)?;
            std::fs::rename(from, sibling(from, ".bak")).context("备份旧配置失败")?;
        }
        Ok(config)
    }

    /// Validate, back up the previous file and atomically replace it.
    pub fn write(&self, config: &Config) -> Result<()> {
        config.validate()?;
        if let Some(parent) = self.file.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = sibling(&self.file, ".tmp");
        std::fs::write(&tmp, config.to_json()?).context("写入临时配置失败")?;
        if self.file.exists() {
            std::fs::copy(&self.file, sibling(&self.file, ".bak")).context("备份配置失败")?;
        }
        std::fs::rename(&tmp, &self.file).context("替换配置文件失败")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> Store {
        let dir = std::env::temp_dir().join(format!("seu-config-{}", rand::random::<u64>()));
        Store::resolve(Some(dir), None).unwrap()
    }

    #[test]
    fn legacy_fields_map_to_json_layout() {
        let legacy = r#"
buffer_minutes = 15
use_system_proxy = true
last_selected_ids = ["a"]
[preferences]
titles = ["T"]
categories = ["C"]
campuses = []
enable_online = false
enable_offline = true
[ocr]
model = "m.onnx"
dictionary = "c.json"
runtime = "r.dll"
"#;
        let c = migrate_legacy(legacy).unwrap();
        assert_eq!(c.filter.titles, ["T"]);
        assert_eq!(c.filter.categories, ["C"]);
        assert!(!c.filter.online && c.filter.offline);
        assert_eq!(c.filter.buffer_minutes, 15);
        assert!(c.network.system_proxy);
        assert_eq!(c.ocr.dictionary, PathBuf::from("c.json"));
        assert_eq!(c.last_selected_ids, ["a"]);
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["ocr"]["charset"], "c.json");
        assert!(migrate_legacy("buffer_minutes = 5000").is_err());
    }

    #[test]
    fn unknown_fields_survive_round_trip() {
        let c =
            Config::from_json(r#"{"version":1,"future":{"x":1},"ui":{"theme":"dark"}}"#).unwrap();
        let back: Value = serde_json::from_str(&c.to_json().unwrap()).unwrap();
        assert_eq!(back["future"]["x"], 1);
        assert_eq!(back["ui"]["theme"], "dark");
        assert_eq!(back["booking"]["captcha_retries"], 2);
    }

    #[test]
    fn set_get_unset_validate_by_key_type() {
        let mut c = Config::default();
        c.set("filter.buffer_minutes", "15").unwrap();
        assert_eq!(c.filter.buffer_minutes, 15);
        assert!(c.set("filter.buffer_minutes", "1441").is_err());
        assert_eq!(c.filter.buffer_minutes, 15);
        c.set("network.system_proxy", "true").unwrap();
        assert!(c.network.system_proxy);
        assert!(c.set("network.system_proxy", "maybe").is_err());
        c.set("filter.titles", "甲；乙").unwrap();
        assert_eq!(c.filter.titles, ["甲", "乙"]);
        c.edit_list("filter.titles", false, &["丙".into()], &["甲".into()])
            .unwrap();
        assert_eq!(c.filter.titles, ["乙", "丙"]);
        assert!(c.set("booking.captcha_retries", "4").is_err());
        assert!(c.set("booking.poll_interval_seconds", "1").is_err());
        assert!(c.set("output.verbosity", "loud").is_err());
        c.set("output.verbosity", "quiet").unwrap();
        assert_eq!(c.output.verbosity, Verbosity::Quiet);
        c.set("ocr.charset", "x.json").unwrap();
        assert_eq!(c.get("ocr.charset").unwrap(), "x.json");
        c.set("ui.theme", "plain").unwrap();
        assert_eq!(c.ui["theme"], "plain");
        assert!(c.set("last_selected_ids", "[]").is_err());
        assert!(c.set("version", "2").is_err());
        assert!(c.set("filter.nope", "1").is_err());
        c.unset("filter.buffer_minutes").unwrap();
        assert_eq!(c.filter.buffer_minutes, 0);
        c.unset("ui.theme").unwrap();
        assert!(c.ui.is_empty());
    }

    #[test]
    fn migration_writes_json_and_backs_up_legacy() {
        let store = temp_store();
        std::fs::write(store.legacy_path(), "buffer_minutes = 30\n").unwrap();
        let declined = store.load(|| Ok(false)).unwrap();
        assert_eq!(declined.source, Source::Legacy);
        assert!(!declined.writable());
        assert!(!store.file.exists());
        let loaded = store.load(|| Ok(true)).unwrap();
        assert_eq!(loaded.source, Source::Migrated);
        assert_eq!(loaded.config.filter.buffer_minutes, 30);
        assert!(store.file.exists());
        assert!(!store.legacy_path().exists());
        assert!(sibling(&store.legacy_path(), ".bak").exists());
        assert_eq!(store.load(|| unreachable!()).unwrap().source, Source::File);
        std::fs::remove_dir_all(&store.dir).unwrap();
    }

    #[test]
    fn broken_legacy_file_is_not_overwritten() {
        let store = temp_store();
        std::fs::write(store.legacy_path(), "buffer_minutes = \"x\"").unwrap();
        assert!(store.load(|| Ok(true)).is_err());
        assert!(store.legacy_path().exists());
        assert!(!store.file.exists());
        std::fs::remove_dir_all(&store.dir).unwrap();
    }

    #[test]
    fn corrupt_default_config_is_set_aside() {
        let store = temp_store();
        std::fs::write(&store.file, "{not json").unwrap();
        let loaded = store.load(|| unreachable!()).unwrap();
        assert_eq!(loaded.source, Source::Recovered);
        assert_eq!(loaded.config, Config::default());
        assert!(sibling(&store.file, ".invalid").exists());
        std::fs::remove_dir_all(&store.dir).unwrap();
    }

    #[test]
    fn corrupt_profile_is_an_error_and_untouched() {
        let store = temp_store();
        let profile = store.dir.join("night.json");
        std::fs::write(&profile, "{not json").unwrap();
        let store = Store::resolve(Some(store.dir.clone()), Some(profile.clone())).unwrap();
        assert!(store.load(|| unreachable!()).is_err());
        assert_eq!(std::fs::read_to_string(&profile).unwrap(), "{not json");
        std::fs::remove_dir_all(&store.dir).unwrap();
    }

    #[test]
    fn write_keeps_previous_version_as_backup() {
        let store = temp_store();
        let mut c = Config::default();
        store.write(&c).unwrap();
        c.filter.buffer_minutes = 20;
        store.write(&c).unwrap();
        let backup = std::fs::read_to_string(sibling(&store.file, ".bak")).unwrap();
        assert_eq!(Config::from_json(&backup).unwrap().filter.buffer_minutes, 0);
        let current = std::fs::read_to_string(&store.file).unwrap();
        assert_eq!(
            Config::from_json(&current).unwrap().filter.buffer_minutes,
            20
        );
        c.filter.buffer_minutes = -1;
        assert!(store.write(&c).is_err());
        std::fs::remove_dir_all(&store.dir).unwrap();
    }
}
