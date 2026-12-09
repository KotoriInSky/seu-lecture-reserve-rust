//! Command-line entry: argument parsing, dispatch, output and exit codes.
mod book;
mod commands;
mod diag;
pub mod exit;
mod interactive;
mod log;
pub mod output;
mod prompt;
mod repl;
mod session;
mod signal;
mod submit;
mod tui;
mod wait;

use crate::config::{Config, Loaded, Store};
use crate::schedule;
use anyhow::Result;
use chrono::NaiveTime;
use clap::{ArgGroup, Args, CommandFactory, Parser, Subcommand};
use exit::{CliError, ErrorKind};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "seu-lecture-reserve",
    version,
    about = "东南大学讲座预约 CLI：无子命令进入交互菜单，带子命令走参数化模式",
    after_help = "示例：\n  seu-lecture-reserve list --candidates\n  seu-lecture-reserve list --json\n  seu-lecture-reserve config set filter.buffer_minutes 15\n  seu-lecture-reserve login --check"
)]
pub struct Cli {
    /// 覆盖数据目录（凭据、会话与默认配置所在目录）
    #[arg(
        short = 'd',
        long,
        global = true,
        env = "SEU_DATA_DIR",
        value_name = "DIR"
    )]
    pub data_dir: Option<PathBuf>,
    /// 使用指定 JSON 配置文件（参数 profile）
    #[arg(
        short = 'c',
        long,
        global = true,
        env = "SEU_CONFIG",
        value_name = "FILE"
    )]
    pub config: Option<PathBuf>,
    /// stdout 只输出一个 JSON 文档；提示信息走 stderr；隐含 --no-input
    #[arg(long, global = true)]
    pub json: bool,
    /// 只保留错误与最终结果
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// 显示步骤细节；-vv 显示时序与重试细节（均脱敏）
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,
    /// 另把详细日志追加写入文件（自动脱敏；超过 5 MB 先改名为 .1）
    #[arg(long, global = true, value_name = "PATH")]
    pub log_file: Option<PathBuf>,
    /// 禁止交互提示；需要输入或确认时直接报错
    #[arg(long, global = true)]
    pub no_input: bool,
    /// 交互模式不读写命令历史
    #[arg(long, global = true, env = "SEU_NO_HISTORY")]
    pub no_history: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// 登录统一认证（--check 只检查已保存会话）
    Login(LoginArgs),
    /// 清除本地会话（--all 同时删除保存的凭据）
    Logout {
        /// 同时删除保存的账号凭据
        #[arg(long)]
        all: bool,
    },
    /// 只读列出讲座、状态与名额
    List(ListArgs),
    /// 只读监控讲座状态变化（不提交）
    Watch(WatchArgs),
    /// 预约指定讲座：有余票直接提交（会写学校数据）
    Book(BookArgs),
    /// 查看或修改本地配置
    #[command(subcommand)]
    Config(ConfigCommand),
    /// 检查或离线测试 OCR
    #[command(subcommand)]
    Ocr(OcrCommand),
    /// 环境自检；--network 时对学校入口做一次只读探测
    Doctor {
        /// 访问学校入口一次（只读），并检查已保存会话是否有效
        #[arg(long)]
        network: bool,
    },
    /// 输出 shell 补全脚本
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// 显示版本
    Version,
}

#[derive(Debug, Subcommand)]
pub enum OcrCommand {
    /// 显示 OCR 配置：本地模型三个路径，或 VLM 接口设置（不显示 API Key）
    Path,
    /// 本地：加载模型、字符表与运行库；VLM：检查 .env 配置是否完整（均不联网）
    Check,
    /// 对一张验证码图片识别一次（本地离线；VLM 会把图片发到接口）
    Test {
        /// 验证码图片（PNG/JPEG）
        #[arg(long, value_name = "PATH")]
        image: PathBuf,
    },
}

#[derive(Debug, Args)]
pub struct WatchArgs {
    #[command(flatten)]
    pub filter: FilterArgs,
    /// 刷新间隔，不小于 5s
    #[arg(long, value_name = "DURATION", default_value = "5s", value_parser = schedule::parse_interval)]
    pub interval: Duration,
    /// 监控到今天的该时刻（HH:MM），距今不超过 30 分钟
    #[arg(long, value_name = "HH:MM", conflicts_with = "timeout", value_parser = schedule::parse_clock)]
    pub until: Option<NaiveTime>,
    /// 最长监控时长，不超过 30m（默认 booking.wait_timeout_seconds）
    #[arg(long, value_name = "DURATION", value_parser = schedule::parse_window)]
    pub timeout: Option<Duration>,
    /// 目标都已离开“未开放”且至少一场可预约时退出
    #[arg(long)]
    pub exit_on_open: bool,
    /// 把本次筛选参数写回当前配置文件
    #[arg(long)]
    pub save: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("target").required(true).multiple(true).args(["id", "titles"])))]
pub struct BookArgs {
    /// 讲座 ID（list --json 中的 id）
    #[arg(long, value_name = "ID", conflicts_with = "titles")]
    pub id: Option<String>,
    #[command(flatten)]
    pub filter: FilterArgs,
    /// 本次使用的 OCR 模型（不保存）
    #[arg(long, value_name = "PATH")]
    pub ocr_model: Option<PathBuf>,
    /// 本次使用的 OCR 字符表（不保存）
    #[arg(long, value_name = "PATH")]
    pub ocr_charset: Option<PathBuf>,
    /// 本次使用的 ONNX Runtime 动态库（不保存）
    #[arg(long, value_name = "PATH")]
    pub ocr_runtime: Option<PathBuf>,
    /// 本次使用的验证码识别方式（不保存）：onnx 本地模型，vlm 读取 .env 的接口配置
    #[arg(long, value_name = "ENGINE")]
    pub ocr_engine: Option<crate::config::OcrEngine>,
    /// 目标未开放时等待开放（booking.wait_open）
    #[arg(long)]
    pub wait_open: bool,
    /// 最长等待，不超过 30m（booking.wait_timeout_seconds）
    #[arg(long, value_name = "DURATION", value_parser = schedule::parse_window)]
    pub wait_timeout: Option<Duration>,
    /// 无开放时间时的刷新间隔，不小于 5s（booking.poll_interval_seconds）
    #[arg(long, value_name = "DURATION", value_parser = schedule::parse_interval)]
    pub poll_interval: Option<Duration>,
    /// 每场验证码额外重试次数 0–3（booking.captcha_retries）
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=3))]
    pub captcha_retries: Option<u8>,
    /// 首次尝试跳过预约检查直接提交（必须与 --yes 同用）
    #[arg(long, requires = "yes")]
    pub fast: bool,
    /// 只登录、读取并做本地检查，打印将提交的场次，不发送写请求
    #[arg(long, conflicts_with = "yes")]
    pub dry_run: bool,
    /// 非交互运行时必须给出，表示允许直接提交（只允许单个目标）
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// 把本次筛选与 booking 参数写回当前配置文件（不含 OCR 路径）
    #[arg(long)]
    pub save: bool,
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// 从 stdin 读取 {"card_number":"…","password":"…"}；只用内存会话，不写盘
    #[arg(long, conflicts_with = "check")]
    pub credentials_stdin: bool,
    /// 兼容旧参数：login 现在总是重新认证
    #[arg(long, conflicts_with = "check")]
    pub force: bool,
    /// 只检查已保存的会话是否有效，不输入或保存凭据
    #[arg(long)]
    pub check: bool,
}

/// Filter overrides shared by list/watch/book; each maps to a config key.
#[derive(Debug, Default, Args)]
pub struct FilterArgs {
    /// 完整讲座标题，可重复；给出后忽略类别与校区（filter.titles）
    #[arg(long = "title", value_name = "TEXT")]
    pub titles: Vec<String>,
    /// 讲座类别，可重复（filter.categories）
    #[arg(long = "category", value_name = "TEXT")]
    pub categories: Vec<String>,
    /// 校区，可重复（filter.campuses）
    #[arg(long = "campus", value_name = "TEXT")]
    pub campuses: Vec<String>,
    /// 是否包含线上讲座（filter.online）
    #[arg(long, value_name = "true|false")]
    pub online: Option<bool>,
    /// 是否包含线下讲座（filter.offline）
    #[arg(long, value_name = "true|false")]
    pub offline: Option<bool>,
    /// 场次间缓冲分钟数 0–1440（filter.buffer_minutes）
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(i64).range(0..=1440))]
    pub buffer_minutes: Option<i64>,
    /// 通过系统代理访问学校（network.system_proxy）
    #[arg(long, overrides_with = "no_proxy")]
    pub proxy: bool,
    /// 不使用系统代理
    #[arg(long, overrides_with = "proxy")]
    pub no_proxy: bool,
}
impl FilterArgs {
    pub fn apply(&self, config: &mut Config) {
        let f = &mut config.filter;
        if !self.titles.is_empty() {
            f.titles = self.titles.clone();
        }
        if !self.categories.is_empty() {
            f.categories = self.categories.clone();
        }
        if !self.campuses.is_empty() {
            f.campuses = self.campuses.clone();
        }
        if let Some(v) = self.online {
            f.online = v;
        }
        if let Some(v) = self.offline {
            f.offline = v;
        }
        if let Some(v) = self.buffer_minutes {
            f.buffer_minutes = v;
        }
        if self.proxy {
            config.network.system_proxy = true;
        } else if self.no_proxy {
            config.network.system_proxy = false;
        }
    }
}

#[derive(Debug, Default, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub filter: FilterArgs,
    /// 列出全部讲座（默认）
    #[arg(long, conflicts_with = "candidates")]
    pub all: bool,
    /// 只列出按筛选与冲突规则可预约的候选
    #[arg(long)]
    pub candidates: bool,
    /// 把本次筛选参数写回当前配置文件
    #[arg(long)]
    pub save: bool,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// 显示配置文件与数据目录路径
    Path,
    /// 显示当前生效配置（JSON）
    Show,
    /// 读取一个键，如 filter.buffer_minutes
    Get { key: String },
    /// 设置一个键；列表键可用 --push/--remove/--clear
    Set {
        key: String,
        value: Option<String>,
        /// 向列表追加一项，可重复
        #[arg(long, value_name = "VALUE")]
        push: Vec<String>,
        /// 从列表移除一项，可重复
        #[arg(long, value_name = "VALUE")]
        remove: Vec<String>,
        /// 先清空列表
        #[arg(long)]
        clear: bool,
        /// 跳过 ocr.* 路径存在性检查
        #[arg(long)]
        force: bool,
    },
    /// 把一个键恢复为默认值
    Unset { key: String },
    /// 用 $VISUAL/$EDITOR（Windows 默认 notepad）编辑配置，保存后校验
    Edit,
    /// 写入默认配置
    Init {
        /// 覆盖已有配置
        #[arg(long)]
        force: bool,
    },
    /// 恢复默认值：指定 KEY 或 --all
    Reset {
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        key: Option<String>,
        #[arg(long)]
        all: bool,
        /// 不再确认
        #[arg(long)]
        force: bool,
    },
    /// 从旧 preferences.toml 迁移
    Migrate {
        /// 旧配置路径（默认数据目录下的 preferences.toml）
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
        /// 只显示迁移结果，不写文件
        #[arg(long)]
        dry_run: bool,
        /// 覆盖已存在的 config.json
        #[arg(long)]
        force: bool,
    },
}

/// Per-run state shared by every command.
pub struct Ctx {
    pub store: Store,
    pub config: Config,
    /// False when the legacy file is used read-only (migration declined).
    pub writable: bool,
    pub json: bool,
    pub quiet: bool,
    pub no_input: bool,
    pub no_history: bool,
}
impl Ctx {
    /// Progress for humans: stdout normally, stderr under `--json`, none under `-q`.
    pub fn info(&self, message: impl std::fmt::Display) {
        if self.quiet {
            return;
        }
        if self.json {
            eprintln!("{message}");
        } else {
            println!("{message}");
        }
    }
    pub fn interactive(&self) -> bool {
        !self.no_input && std::io::stdin().is_terminal()
    }
    pub fn require_input(&self, what: &str) -> Result<()> {
        if self.interactive() {
            Ok(())
        } else {
            Err(CliError::new(
                ErrorKind::Usage,
                format!("{what}需要交互输入，但当前禁止交互"),
            )
            .hint("在终端中运行，或去掉 --no-input/--json")
            .into())
        }
    }
    pub fn save(&self, config: &Config) -> Result<()> {
        if !self.writable {
            return Err(
                CliError::new(ErrorKind::Usage, "旧配置尚未迁移，不能保存修改")
                    .hint("运行 seu-lecture-reserve config migrate")
                    .into(),
            );
        }
        self.store.write(config)
    }
}

fn load(store: &Store, ask: bool) -> Result<Loaded> {
    store.load(|| {
        if !ask {
            return Ok(true);
        }
        Ok(inquire::Confirm::new(&format!(
            "检测到旧配置 {}，迁移为 config.json？",
            store.legacy_path().display()
        ))
        .with_default(true)
        .prompt()?)
    })
}

fn execute(cli: Cli) -> Result<()> {
    let no_input = cli.no_input || cli.json;
    let store = Store::resolve(cli.data_dir, cli.config)?;
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if cli.command.is_none() && cli.json {
        return Err(CliError::new(ErrorKind::Usage, "交互模式不支持 --json")
            .hint("与子命令一起使用，例如 seu-lecture-reserve list --json")
            .into());
    }
    if cli.command.is_none() && !tty {
        return Err(CliError::new(
            ErrorKind::Usage,
            "交互模式需要真实终端（当前 stdin/stdout 被重定向）",
        )
        .hint("改用参数化命令，例如：seu-lecture-reserve list --json；seu-lecture-reserve --help")
        .into());
    }
    // These subcommands manage the file themselves and must not trigger migration.
    let skip_load = matches!(
        cli.command,
        Some(Command::Version)
            | Some(Command::Completions { .. })
            | Some(Command::Config(
                ConfigCommand::Path | ConfigCommand::Init { .. } | ConfigCommand::Migrate { .. }
            ))
    );
    let loaded = if skip_load {
        Loaded {
            config: Config::default(),
            source: crate::config::Source::Defaults,
            notices: vec![],
        }
    } else {
        load(&store, !no_input && std::io::stdin().is_terminal())?
    };
    // CLI flags win over `output.*`; logging must be ready before any request.
    let output = &loaded.config.output;
    let level = match (cli.verbose, output.verbosity) {
        (0, crate::config::Verbosity::Verbose) => 1,
        (0, crate::config::Verbosity::Debug) => 2,
        (n, _) => n,
    };
    log::init(
        level,
        cli.log_file.as_deref().or(output.log_file.as_deref()),
    )?;
    let quiet =
        cli.quiet || (cli.verbose == 0 && output.verbosity == crate::config::Verbosity::Quiet);
    let ctx = Ctx {
        writable: loaded.writable(),
        config: loaded.config,
        store,
        json: cli.json,
        quiet,
        no_input,
        no_history: cli.no_history,
    };
    for notice in &loaded.notices {
        eprintln!("{notice}");
    }
    let mut slot = None;
    match cli.command {
        None => repl::run(ctx),
        Some(Command::Version) => {
            if ctx.json {
                output::print_json(&serde_json::json!({"version": env!("CARGO_PKG_VERSION")}))
            } else {
                println!("seu-lecture-reserve {}", env!("CARGO_PKG_VERSION"));
                Ok(())
            }
        }
        Some(Command::Login(args)) => commands::login(&ctx, &args, &mut slot),
        Some(Command::Logout { all }) => commands::logout(&ctx, all, &mut slot),
        Some(Command::List(args)) => commands::list(&ctx, &args, &mut slot),
        Some(Command::Watch(args)) => wait::watch(&ctx, &args, &mut slot),
        Some(Command::Book(args)) => book::book(&ctx, &args, &mut slot),
        Some(Command::Config(cmd)) => commands::config(&ctx, cmd),
        Some(Command::Ocr(cmd)) => diag::ocr(&ctx, cmd),
        Some(Command::Doctor { network }) => diag::doctor(&ctx, network),
        Some(Command::Completions { shell }) => {
            clap_complete::generate(
                shell,
                &mut Cli::command(),
                "seu-lecture-reserve",
                &mut std::io::stdout(),
            );
            Ok(())
        }
    }
}

/// Keep a console window open when it was opened just for this process
/// (e.g. a shortcut or double-click), so the final result stays readable.
fn pause_if_console_owned() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::GetConsoleProcessList;
        let mut ids = [0u32; 4];
        // SAFETY: the buffer is valid for its full length for the duration of the call.
        let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
        if count == 1 && std::io::stdin().is_terminal() {
            eprintln!("按回车键关闭窗口……");
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
        }
    }
}

/// Parse arguments, run, and return the process exit code.
pub fn main() -> i32 {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 1 } else { 0 };
        }
    };
    let json = cli.json;
    let one_shot = cli.command.is_some();
    signal::install();
    let code = match execute(cli) {
        Ok(()) => 0,
        Err(error) => {
            let kind = exit::classify(&error);
            if json {
                eprintln!("{}", exit::error_json(&error, kind));
            } else if kind == ErrorKind::Cancelled {
                match error.downcast_ref::<CliError>() {
                    Some(e) => eprintln!("{}", e.message),
                    None => eprintln!("已取消。"),
                }
            } else {
                eprintln!("错误：{error:#}");
                if let Some(hint) = exit::hint_for(&error, kind) {
                    eprintln!("提示：{hint}");
                }
            }
            kind.code()
        }
    };
    tui::restore_terminal();
    if one_shot {
        pause_if_console_owned();
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("seu-lecture-reserve").chain(args.iter().copied()))
    }

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn filter_flags_override_config_only_when_given() {
        let cli = parse(&[
            "list",
            "--title",
            "甲",
            "--title",
            "乙",
            "--online",
            "false",
            "--buffer-minutes",
            "15",
            "--proxy",
            "--candidates",
        ])
        .unwrap();
        let Some(Command::List(args)) = cli.command else {
            panic!("expected list");
        };
        assert!(args.candidates);
        let mut config = Config::default();
        config.filter.campuses = vec!["九龙湖校区".into()];
        args.filter.apply(&mut config);
        assert_eq!(config.filter.titles, ["甲", "乙"]);
        assert_eq!(config.filter.campuses, ["九龙湖校区"]);
        assert!(!config.filter.online && config.filter.offline);
        assert_eq!(config.filter.buffer_minutes, 15);
        assert!(config.network.system_proxy);
        assert_eq!(config.last_selected_ids, Vec::<String>::new());
    }

    #[test]
    fn invalid_or_conflicting_flags_are_rejected() {
        assert!(parse(&["list", "--buffer-minutes", "1441"]).is_err());
        assert!(parse(&["list", "--online", "maybe"]).is_err());
        assert!(parse(&["list", "--all", "--candidates"]).is_err());
        assert!(parse(&["login", "--check", "--force"]).is_err());
        assert!(parse(&["config", "reset"]).is_err());
        assert!(parse(&["list", "--password", "x"]).is_err());
        let cli = parse(&["list", "--proxy", "--no-proxy"]).unwrap();
        let Some(Command::List(args)) = cli.command else {
            panic!("expected list");
        };
        let mut config = Config::default();
        config.network.system_proxy = true;
        args.filter.apply(&mut config);
        assert!(!config.network.system_proxy);
    }

    #[test]
    fn book_flag_constraints_follow_spec() {
        assert!(parse(&["book", "--title", "甲", "--fast"]).is_err());
        assert!(parse(&["book", "--title", "甲", "--fast", "--yes"]).is_ok());
        assert!(parse(&["book", "--title", "甲", "--dry-run", "--yes"]).is_err());
        assert!(parse(&["book", "--wait-open"]).is_err());
        assert!(parse(&["book", "--id", "a", "--title", "甲"]).is_err());
        assert!(parse(&["book", "--id", "a", "--wait-timeout", "31m"]).is_err());
        assert!(parse(&["book", "--id", "a", "--poll-interval", "1s"]).is_err());
        assert!(parse(&["book", "--id", "a", "--captcha-retries", "4"]).is_err());
        let cli = parse(&[
            "book",
            "--id",
            "a",
            "--wait-open",
            "--wait-timeout",
            "10m",
            "-y",
        ])
        .unwrap();
        let Some(Command::Book(args)) = cli.command else {
            panic!("expected book");
        };
        assert!(args.yes && args.wait_open);
        assert_eq!(args.wait_timeout, Some(Duration::from_secs(600)));
        assert!(parse(&["watch", "--interval", "4s"]).is_err());
        assert!(parse(&["watch", "--until", "19:00", "--timeout", "5m"]).is_err());
        assert!(parse(&["watch", "--until", "7pm"]).is_err());
    }

    #[test]
    fn m4_commands_parse() {
        assert!(matches!(
            parse(&["ocr", "test", "--image", "a.png"]).unwrap().command,
            Some(Command::Ocr(OcrCommand::Test { .. }))
        ));
        assert!(parse(&["ocr", "test"]).is_err());
        assert!(matches!(
            parse(&["doctor", "--network"]).unwrap().command,
            Some(Command::Doctor { network: true })
        ));
        assert!(parse(&["completions", "powershell"]).is_ok());
        assert!(parse(&["completions", "cmd"]).is_err());
        let cli = parse(&["list", "-vv", "--log-file", "x.log"]).unwrap();
        assert_eq!(cli.verbose, 2);
        assert_eq!(cli.log_file, Some(PathBuf::from("x.log")));
    }

    #[test]
    fn global_flags_work_after_subcommand() {
        let cli = parse(&["list", "--json", "-d", "x", "-q"]).unwrap();
        assert!(cli.json && cli.quiet);
        assert_eq!(cli.data_dir, Some(PathBuf::from("x")));
    }
}
