//! Black-box tests of the binary. None of these commands touch the network.
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("seu-cli-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_seu-lecture-reserve"))
        .arg("-d")
        .arg(dir)
        .args(args)
        .env_remove("SEU_CONFIG")
        .env_remove("SEU_DATA_DIR")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}
fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn help_and_version_exit_zero() {
    let dir = TempDir::new();
    let help = run(&dir.0, &["--help"]);
    assert_eq!(help.status.code(), Some(0));
    for word in ["login", "list", "config", "--json"] {
        assert!(stdout(&help).contains(word), "help lacks {word}");
    }
    let version = run(&dir.0, &["--version"]);
    assert!(stdout(&version).contains(env!("CARGO_PKG_VERSION")));
    let version = run(&dir.0, &["version", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&version.stdout).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn usage_errors_exit_one() {
    let dir = TempDir::new();
    assert_eq!(run(&dir.0, &["frobnicate"]).status.code(), Some(1));
    assert_eq!(
        run(&dir.0, &["list", "--buffer-minutes", "5000"])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        run(&dir.0, &["list", "--password", "x"]).status.code(),
        Some(1)
    );
}

#[test]
fn interactive_mode_without_terminal_explains_alternatives() {
    let dir = TempDir::new();
    let out = run(&dir.0, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("交互模式需要真实终端"));
    assert!(stderr(&out).contains("list --json"));
}

#[test]
fn interactive_mode_rejects_json() {
    let dir = TempDir::new();
    let out = run(&dir.0, &["--json"]);
    assert_eq!(out.status.code(), Some(1));
    let e: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(e["error"]["kind"], "usage");
}

#[test]
fn config_set_get_unset_round_trip() {
    let dir = TempDir::new();
    let file = dir.0.join("config.json");
    assert_eq!(run(&dir.0, &["config", "init"]).status.code(), Some(0));
    assert!(file.exists());
    assert_eq!(run(&dir.0, &["config", "init"]).status.code(), Some(1));
    let set = run(&dir.0, &["config", "set", "filter.buffer_minutes", "15"]);
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    assert_eq!(
        stdout(&run(&dir.0, &["config", "get", "filter.buffer_minutes"])).trim(),
        "15"
    );
    let bad = run(&dir.0, &["config", "set", "filter.buffer_minutes", "5000"]);
    assert_eq!(bad.status.code(), Some(1));
    let readonly = run(&dir.0, &["config", "set", "last_selected_ids", "[]"]);
    assert_eq!(readonly.status.code(), Some(1));
    let pushed = run(
        &dir.0,
        &[
            "config",
            "set",
            "filter.titles",
            "--push",
            "甲",
            "--push",
            "乙",
        ],
    );
    assert_eq!(pushed.status.code(), Some(0), "{}", stderr(&pushed));
    let got = run(&dir.0, &["config", "get", "filter.titles", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&got.stdout).unwrap();
    assert_eq!(v["value"], serde_json::json!(["甲", "乙"]));
    let missing = run(&dir.0, &["config", "set", "ocr.model", "nope.onnx"]);
    assert_eq!(missing.status.code(), Some(1));
    let forced = run(
        &dir.0,
        &["config", "set", "ocr.model", "nope.onnx", "--force"],
    );
    assert_eq!(forced.status.code(), Some(0));
    assert_eq!(
        run(&dir.0, &["config", "unset", "filter.buffer_minutes"])
            .status
            .code(),
        Some(0)
    );
    let show = run(&dir.0, &["config", "show"]);
    let v: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(v["filter"]["buffer_minutes"], 0);
    assert_eq!(v["ocr"]["model"], "nope.onnx");
    assert!(dir.0.join("config.json.bak").exists());
}

#[test]
fn legacy_preferences_migrate_without_terminal() {
    let dir = TempDir::new();
    std::fs::write(
        dir.0.join("preferences.toml"),
        "buffer_minutes = 20\nuse_system_proxy = true\n[preferences]\ntitles = [\"T\"]\n",
    )
    .unwrap();
    let dry = run(&dir.0, &["config", "migrate", "--dry-run"]);
    assert_eq!(dry.status.code(), Some(0), "{}", stderr(&dry));
    assert!(!dir.0.join("config.json").exists());
    let show = run(&dir.0, &["config", "show"]);
    assert_eq!(show.status.code(), Some(0), "{}", stderr(&show));
    let v: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(v["filter"]["buffer_minutes"], 20);
    assert_eq!(v["filter"]["titles"], serde_json::json!(["T"]));
    assert_eq!(v["network"]["system_proxy"], true);
    assert!(dir.0.join("config.json").exists());
    assert!(dir.0.join("preferences.toml.bak").exists());
    assert!(!dir.0.join("preferences.toml").exists());
}

#[test]
fn profile_file_is_used_and_default_untouched() {
    let dir = TempDir::new();
    let profile = dir.0.join("night.json");
    let set = run(
        &dir.0,
        &[
            "-c",
            profile.to_str().unwrap(),
            "config",
            "set",
            "network.system_proxy",
            "true",
        ],
    );
    assert_eq!(set.status.code(), Some(0), "{}", stderr(&set));
    assert!(profile.exists());
    assert!(!dir.0.join("config.json").exists());
    let path = run(
        &dir.0,
        &["-c", profile.to_str().unwrap(), "config", "path", "--json"],
    );
    let v: serde_json::Value = serde_json::from_slice(&path.stdout).unwrap();
    assert!(v["config_file"].as_str().unwrap().ends_with("night.json"));
}

#[test]
fn logout_is_idempotent_and_json_errors_go_to_stderr() {
    let dir = TempDir::new();
    let out = run(&dir.0, &["logout", "--all", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["removed"], serde_json::json!([]));
    let bad = run(&dir.0, &["config", "get", "filter.nope", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(bad.stdout.is_empty());
    let e: serde_json::Value = serde_json::from_slice(&bad.stderr).unwrap();
    assert_eq!(e["error"]["kind"], "usage");
}

#[cfg(windows)]
#[test]
fn login_check_without_session_is_auth_error() {
    let dir = TempDir::new();
    let out = run(&dir.0, &["login", "--check"]);
    assert_eq!(out.status.code(), Some(3), "{}", stderr(&out));
}

#[test]
fn book_refuses_before_network_without_confirmation_or_ocr() {
    let dir = TempDir::new();
    // --json forbids prompts, so an unconfirmed booking must stop immediately.
    let out = run(&dir.0, &["book", "--title", "甲", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    let e: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(e["error"]["hint"].as_str().unwrap().contains("--yes"));
    // With --yes but no OCR configured it stops before logging in.
    let out = run(&dir.0, &["book", "--id", "x", "--yes"]);
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(stderr(&out).contains("OCR"));
    let out = run(&dir.0, &["book", "--title", "甲", "--fast"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn doctor_runs_offline_and_reports_json() {
    let dir = TempDir::new();
    let out = run(&dir.0, &["doctor", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true);
    let names: Vec<_> = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains(&"数据目录".to_owned()));
    assert!(names.contains(&"OCR".to_owned()));
    assert!(!names.contains(&"学校入口".to_owned()));
}

#[test]
fn ocr_commands_need_configuration() {
    let dir = TempDir::new();
    let path = run(&dir.0, &["ocr", "path", "--json"]);
    assert_eq!(path.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&path.stdout).unwrap();
    assert_eq!(v["model"]["exists"], false);
    let check = run(&dir.0, &["ocr", "check"]);
    assert_eq!(check.status.code(), Some(1));
    assert!(stderr(&check).contains("OCR 尚未配置"));
}

#[test]
fn completions_and_log_file() {
    let dir = TempDir::new();
    let out = run(&dir.0, &["completions", "powershell"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).contains("seu-lecture-reserve"));
    let log = dir.0.join("run.log");
    let out = run(
        &dir.0,
        &["config", "show", "-vv", "--log-file", log.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(log.exists());
}
