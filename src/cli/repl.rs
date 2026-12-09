//! Interactive REPL: `seu ▸` prompt, `/` commands, history and completion.
use super::exit::{self, ErrorKind};
use super::interactive::{self, MenuAction};
use super::prompt::Terminal;
use super::session::Session;
use super::tui;
use super::{
    BookArgs, ConfigCommand, Ctx, ListArgs, LoginArgs, OcrCommand, WatchArgs, book, commands, diag,
    wait,
};
use crate::storage;
use anyhow::{Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use rustyline::completion::{Completer, Pair};
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{Cmd, Context, Editor, Helper, KeyCode, KeyEvent, Modifiers, Movement};
use std::io::IsTerminal;

const PROMPT: &str = "seu ▸ ";
const KEYS: &str = "回车 打开菜单 · Esc 返回/清空 · Tab 补全 · ↑↓ 历史 · Ctrl+R 搜索 · ? 帮助";
/// Grey hint after the empty prompt, like a bottom bar of shortcuts.
const IDLE_HINT: &str = "回车 菜单 · / 命令 · Tab 补全 · ↑↓ 历史 · Ctrl+R 搜索 · Ctrl+D 退出";

#[derive(Debug, Parser)]
#[command(
    name = "/",
    no_binary_name = true,
    disable_help_subcommand = true,
    disable_version_flag = true
)]
struct Line {
    #[command(subcommand)]
    command: ReplCommand,
}

#[derive(Debug, Subcommand)]
enum ReplCommand {
    /// 登录或检查会话
    Login(LoginArgs),
    /// 清除会话（--all 同时删除凭据）
    Logout {
        #[arg(long)]
        all: bool,
    },
    /// 只读列出讲座
    List(ListArgs),
    /// 预约：不带参数走菜单流程；带参数同 book 子命令
    Book {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 只读监控讲座状态变化
    Watch(WatchArgs),
    /// 查看或修改配置；不带参数时编辑筛选与网络偏好
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    /// 不带参数：配置 OCR 文件路径；或 /ocr path|check|test --image <图片>
    Ocr {
        #[command(subcommand)]
        command: Option<OcrCommand>,
    },
    /// 环境自检；--network 时对学校入口做一次只读探测
    Doctor {
        #[arg(long)]
        network: bool,
    },
    /// 打开菜单
    Menu,
    /// 显示登录、代理与 OCR 状态
    Status,
    /// 帮助；/help <命令> 查看参数
    Help { command: Option<String> },
    /// 清屏
    Clear,
    /// 显示版本
    Version,
    /// 退出
    #[command(alias = "exit")]
    Quit,
}

/// `/book` arguments, parsed like the `book` subcommand.
#[derive(Debug, Parser)]
#[command(name = "/book", no_binary_name = true)]
struct BookLine {
    #[command(flatten)]
    args: BookArgs,
}

enum Flow {
    Continue,
    Quit,
}

/// Split a command line into words, honouring "…", '…' and “…” quotes.
pub fn split_words(line: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => current.push(c),
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    in_word = true;
                }
                '“' => {
                    quote = Some('”');
                    in_word = true;
                }
                c if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut current));
                        in_word = false;
                    }
                }
                c => {
                    current.push(c);
                    in_word = true;
                }
            },
        }
    }
    if quote.is_some() {
        bail!("引号没有闭合");
    }
    if in_word {
        words.push(current);
    }
    Ok(words)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn command_names() -> Vec<String> {
    Line::command()
        .get_subcommands()
        .flat_map(|c| std::iter::once(c.get_name()).chain(c.get_all_aliases()))
        .map(str::to_owned)
        .collect()
}

pub fn suggest(word: &str) -> Option<String> {
    command_names()
        .into_iter()
        .map(|n| (distance(word, &n), n))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, n)| n)
}

#[derive(Debug, PartialEq, Eq)]
enum Input {
    Menu,
    Help,
    Quit,
    Command(Vec<String>),
    Unknown(String, Option<String>),
    NotCommand(Option<String>),
}

fn classify(line: &str) -> Result<Input> {
    let line = line.trim();
    Ok(match line {
        "" => Input::Menu,
        "?" => Input::Help,
        "exit" | "quit" | "q" => Input::Quit,
        _ => match line.strip_prefix('/') {
            Some(rest) => {
                let words = split_words(rest)?;
                match words.first() {
                    None => Input::Help,
                    Some(w) if command_names().contains(w) => Input::Command(words),
                    Some(w) => Input::Unknown(w.clone(), suggest(w)),
                }
            }
            None => Input::NotCommand(
                split_words(line)
                    .ok()
                    .and_then(|w| w.first().and_then(|w| suggest(w))),
            ),
        },
    })
}

fn status_line(ctx: &Ctx, slot: &Option<Session>) -> String {
    let login = if slot.as_ref().is_some_and(|s| s.verified) {
        "已登录"
    } else if storage::persistence_available() && ctx.store.session_path().exists() {
        "会话已保存"
    } else {
        "未登录"
    };
    let ocr = &ctx.config.ocr;
    let ocr = if ocr.engine == crate::config::OcrEngine::Vlm {
        "VLM"
    } else if !ocr.is_configured() {
        "未配置"
    } else if [&ocr.model, &ocr.dictionary, &ocr.runtime]
        .iter()
        .all(|p| p.is_file())
    {
        "就绪"
    } else {
        "路径失效"
    };
    let proxy = if ctx.config.network.system_proxy {
        "开"
    } else {
        "关"
    };
    format!("[{login}] [代理:{proxy}] [OCR:{ocr}]")
}

fn help() {
    println!("命令：");
    for sub in Line::command().get_subcommands() {
        println!(
            "  /{:<8} {}",
            sub.get_name(),
            sub.get_about().map(|s| s.to_string()).unwrap_or_default()
        );
    }
    println!("  回车       打开菜单（菜单中 Esc 返回）");
    println!("\n按键：{KEYS}；Ctrl+D 或 /quit 退出，根提示符连按两次 Ctrl+C 也会退出。");
    println!(
        "示例：/list --candidates --title \"【线上】示例讲座\"    /config set filter.buffer_minutes 15"
    );
}

fn reload(ctx: &mut Ctx) -> Result<()> {
    if ctx.writable {
        ctx.config = ctx.store.load(|| Ok(false))?.config;
    }
    Ok(())
}

fn dispatch(ctx: &mut Ctx, slot: &mut Option<Session>, words: Vec<String>) -> Result<Flow> {
    let command = match Line::try_parse_from(words) {
        Ok(line) => line.command,
        Err(e) => {
            let _ = e.print();
            return Ok(Flow::Continue);
        }
    };
    let mut prompt = Terminal;
    match command {
        ReplCommand::Login(args) => {
            if args.credentials_stdin {
                bail!("交互模式中请直接使用 /login；--credentials-stdin 仅用于管道");
            }
            commands::login(ctx, &args, slot)?;
        }
        ReplCommand::Logout { all } => commands::logout(ctx, all, slot)?,
        ReplCommand::List(args) => commands::list(ctx, &args, slot)?,
        ReplCommand::Book { args } if args.is_empty() => {
            interactive::run_action(ctx, &mut prompt, slot, MenuAction::Book)?
        }
        ReplCommand::Book { args } => match BookLine::try_parse_from(args) {
            Ok(line) => book::book(ctx, &line.args, slot)?,
            Err(e) => {
                let _ = e.print();
            }
        },
        ReplCommand::Watch(args) => wait::watch(ctx, &args, slot)?,
        ReplCommand::Config { command: None } => {
            interactive::run_action(ctx, &mut prompt, slot, MenuAction::Preferences)?
        }
        ReplCommand::Config {
            command: Some(command),
        } => {
            let result = commands::config(ctx, command);
            reload(ctx)?;
            result?;
        }
        ReplCommand::Ocr { command: None } => {
            interactive::run_action(ctx, &mut prompt, slot, MenuAction::Ocr)?
        }
        ReplCommand::Ocr {
            command: Some(command),
        } => diag::ocr(ctx, command)?,
        ReplCommand::Doctor { network } => diag::doctor(ctx, network)?,
        ReplCommand::Menu => interactive::run_menu(ctx, &mut prompt, slot)?,
        ReplCommand::Status => println!("{}", status_line(ctx, slot)),
        ReplCommand::Help { command: None } => help(),
        ReplCommand::Help {
            command: Some(name),
        } => {
            let mut root = Line::command();
            match root.find_subcommand_mut(&name) {
                Some(sub) => sub.print_help()?,
                None => println!(
                    "未知命令 /{name}{}",
                    suggest(&name)
                        .map(|s| format!("，是否想输入 /{s}？"))
                        .unwrap_or_default()
                ),
            }
        }
        ReplCommand::Clear => print!("\x1b[2J\x1b[H"),
        ReplCommand::Version => println!("seu-lecture-reserve {}", env!("CARGO_PKG_VERSION")),
        ReplCommand::Quit => return Ok(Flow::Quit),
    }
    Ok(Flow::Continue)
}

/// Report a command failure without leaving the REPL.
fn report(error: &anyhow::Error) {
    let kind = exit::classify(error);
    if kind == ErrorKind::Cancelled {
        println!("已返回。");
        return;
    }
    eprintln!("错误：{error:#}");
    if let Some(hint) = exit::hint_for(error, kind) {
        eprintln!("提示：{hint}");
    }
}

struct ReplHelper {
    commands: Vec<String>,
    /// Command (and alias) name → one-line description.
    abouts: Vec<(String, String)>,
    flags: Vec<(String, Vec<String>)>,
    config_commands: Vec<String>,
    config_keys: Vec<String>,
    /// Dim the inline hint; off when stdout is redirected or colour is disabled.
    dim: bool,
}
impl ReplHelper {
    fn new() -> Self {
        let root = Line::command();
        let longs = |c: &clap::Command| -> Vec<String> {
            c.get_arguments()
                .filter_map(|a| a.get_long())
                .map(|l| format!("--{l}"))
                .collect()
        };
        let mut flags = Vec::new();
        for sub in root.get_subcommands() {
            flags.push((sub.get_name().to_owned(), longs(sub)));
            for nested in sub.get_subcommands() {
                flags.push((
                    format!("{} {}", sub.get_name(), nested.get_name()),
                    longs(nested),
                ));
            }
        }
        // `/book` forwards raw words; complete the options of the real parser.
        if let Some(entry) = flags.iter_mut().find(|(k, _)| k == "book") {
            entry.1 = longs(&BookLine::command());
        }
        let config_commands = root
            .find_subcommand("config")
            .map(|c| {
                c.get_subcommands()
                    .map(|s| s.get_name().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        let mut abouts = Vec::new();
        for sub in root.get_subcommands() {
            let about = sub.get_about().map(|a| a.to_string()).unwrap_or_default();
            for name in std::iter::once(sub.get_name()).chain(sub.get_all_aliases()) {
                abouts.push((name.to_owned(), about.clone()));
            }
        }
        Self {
            commands: command_names(),
            abouts,
            flags,
            config_commands,
            config_keys: crate::config::Config::keys(),
            dim: false,
        }
    }

    /// Inline grey hint for the text before the cursor: shortcuts on an empty
    /// line, the rest of a command name with its description, or the options
    /// not yet used after `/command `.
    fn hint_for(&self, line: &str) -> Option<String> {
        if line.is_empty() {
            return Some(format!("  {IDLE_HINT}"));
        }
        let rest = line.strip_prefix('/')?;
        if !rest.contains(char::is_whitespace) {
            let (name, about) = self.abouts.iter().find(|(n, _)| n.starts_with(rest))?;
            return Some(format!("{}  {about}", &name[rest.len()..]));
        }
        if !line.ends_with(' ') {
            return None;
        }
        let words: Vec<_> = rest.split_whitespace().collect();
        if words == ["config"] {
            return Some(self.config_commands.join(" | "));
        }
        let key = match words.as_slice() {
            ["config", sub, ..] => format!("config {sub}"),
            [first, ..] => (*first).to_owned(),
            [] => return None,
        };
        let flags = &self.flags.iter().find(|(k, _)| *k == key)?.1;
        let unused: Vec<_> = flags
            .iter()
            .filter(|f| *f != "--help" && !words.contains(&f.as_str()))
            .collect();
        if unused.is_empty() {
            return None;
        }
        let shown: Vec<_> = unused.iter().take(5).map(|f| f.as_str()).collect();
        let more = if unused.len() > shown.len() {
            " …（Tab 查看全部）"
        } else {
            ""
        };
        Some(format!("{}{more}", shown.join(" ")))
    }

    fn candidates(&self, line: &str) -> (usize, Vec<String>) {
        let Some(rest) = line.strip_prefix('/') else {
            return (0, vec![]);
        };
        let start = line.rfind(char::is_whitespace).map_or(0, |i| i + 1);
        let word = &line[start..];
        if start == 0 {
            let found = self
                .commands
                .iter()
                .filter(|c| c.starts_with(rest))
                .map(|c| format!("/{c}"))
                .collect();
            return (0, found);
        }
        let before: Vec<_> = line[1..start].split_whitespace().collect();
        let pick = |options: &[String]| -> Vec<String> {
            options
                .iter()
                .filter(|o| o.starts_with(word))
                .cloned()
                .collect()
        };
        let found = if word.starts_with('-') {
            let key = if before.first() == Some(&"config") && before.len() > 1 {
                format!("config {}", before[1])
            } else {
                before.first().copied().unwrap_or_default().to_owned()
            };
            self.flags
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, f)| pick(f))
                .unwrap_or_default()
        } else {
            match before.as_slice() {
                ["config"] => pick(&self.config_commands),
                ["config", "get" | "set" | "unset" | "reset"] => pick(&self.config_keys),
                ["help"] => pick(&self.commands),
                _ => vec![],
            }
        };
        (start, found)
    }
}
impl Completer for ReplHelper {
    type Candidate = Pair;
    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let (start, found) = self.candidates(&line[..pos]);
        Ok((
            start,
            found
                .into_iter()
                .map(|c| Pair {
                    display: c.clone(),
                    replacement: c,
                })
                .collect(),
        ))
    }
}
impl Hinter for ReplHelper {
    type Hint = String;
    fn hint(&self, line: &str, pos: usize, _: &Context<'_>) -> Option<String> {
        if pos == line.len() {
            self.hint_for(line)
        } else {
            None
        }
    }
}
impl Highlighter for ReplHelper {
    fn highlight_hint<'h>(&self, hint: &'h str) -> std::borrow::Cow<'h, str> {
        if self.dim {
            format!("\x1b[2m{hint}\x1b[0m").into()
        } else {
            hint.into()
        }
    }
}
impl Validator for ReplHelper {}
impl Helper for ReplHelper {}

/// History file lines in rustyline's `#V2` format (`\\` and `\n` escaped),
/// so both prompts share one file.
pub fn parse_history(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| *l != "#V2" && !l.is_empty())
        .map(|l| {
            let mut out = String::new();
            let mut chars = l.chars();
            while let Some(c) = chars.next() {
                match (c, c == '\\') {
                    (_, true) => match chars.next() {
                        Some('n') => out.push('\n'),
                        Some(other) => out.push(other),
                        None => out.push('\\'),
                    },
                    (c, false) => out.push(c),
                }
            }
            out
        })
        .collect()
}

pub fn format_history(lines: &[String]) -> String {
    let mut out = String::from("#V2\n");
    for line in lines {
        out.push_str(&line.replace('\\', "\\\\").replace('\n', "\\n"));
        out.push('\n');
    }
    out
}

const MAX_HISTORY: usize = 500;

/// The boxed prompt needs ANSI scroll regions; old consoles fall back.
fn ansi_ok() -> bool {
    #[cfg(windows)]
    {
        crossterm::ansi_support::supports_ansi()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

enum Read {
    Line(String),
    Interrupted,
    Eof,
}

/// The boxed Claude Code–style prompt, or rustyline as a fallback.
enum Reader {
    Boxed(Box<tui::Editor>, ReplHelper),
    Simple(Box<Editor<ReplHelper, DefaultHistory>>),
}
impl Reader {
    fn new(ctx: &Ctx, history: Option<&std::path::Path>) -> Result<Self> {
        let color = std::io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none()
            && ctx.config.output.color != crate::config::Color::Never;
        let boxed = std::io::stdout().is_terminal()
            && ansi_ok()
            && std::env::var("TERM").map_or(true, |t| t != "dumb")
            && crossterm::terminal::size().is_ok_and(|(w, _)| w >= 40)
            && ctx.config.ui.get("prompt").and_then(|v| v.as_str()) != Some("simple");
        let helper = ReplHelper {
            dim: color,
            ..ReplHelper::new()
        };
        if boxed {
            let lines = history
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| parse_history(&t))
                .unwrap_or_default();
            return Ok(Self::Boxed(
                Box::new(tui::Editor::new(lines, color)),
                helper,
            ));
        }
        let config = rustyline::Config::builder()
            .max_history_size(MAX_HISTORY)?
            .history_ignore_dups(true)?
            .auto_add_history(false)
            .build();
        let mut editor: Editor<ReplHelper, DefaultHistory> = Editor::with_config(config)?;
        editor.set_helper(Some(helper));
        editor.bind_sequence(
            KeyEvent(KeyCode::Esc, Modifiers::NONE),
            Cmd::Kill(Movement::WholeLine),
        );
        if let Some(path) = history {
            // A missing or unreadable history file only means an empty history.
            let _ = editor.load_history(path);
        }
        Ok(Self::Simple(Box::new(editor)))
    }
    fn boxed(&self) -> bool {
        matches!(self, Self::Boxed(..))
    }
    fn read(&mut self, status: &str) -> Result<Read> {
        match self {
            Self::Boxed(editor, helper) => Ok(match editor.read_line(helper, status)? {
                tui::ReadResult::Line(line) => Read::Line(line),
                tui::ReadResult::Interrupted => Read::Interrupted,
                tui::ReadResult::Eof => Read::Eof,
            }),
            Self::Simple(editor) => match editor.readline(PROMPT) {
                Ok(line) => Ok(Read::Line(line)),
                Err(rustyline::error::ReadlineError::Interrupted) => Ok(Read::Interrupted),
                Err(rustyline::error::ReadlineError::Eof) => Ok(Read::Eof),
                Err(e) => Err(e.into()),
            },
        }
    }
    fn add_history(&mut self, line: &str) {
        match self {
            Self::Boxed(editor, _) => {
                let history = &mut editor.state.history;
                if history.last().map(String::as_str) != Some(line) {
                    history.push(line.to_owned());
                }
                let excess = history.len().saturating_sub(MAX_HISTORY);
                history.drain(..excess);
            }
            Self::Simple(editor) => {
                let _ = editor.add_history_entry(line);
            }
        }
    }
    fn close(&mut self) {
        if let Self::Boxed(editor, _) = self {
            editor.close();
        }
    }
    fn save(&mut self, path: &std::path::Path) -> Result<()> {
        match self {
            Self::Boxed(editor, _) => {
                std::fs::write(path, format_history(&editor.state.history))?;
            }
            Self::Simple(editor) => editor.save_history(path)?,
        }
        Ok(())
    }
}

impl tui::Assist for ReplHelper {
    fn suggest(&self, before: &str) -> (usize, Vec<tui::Suggestion>) {
        let (start, found) = self.candidates(before);
        let items = found
            .into_iter()
            .map(|text| {
                let about = text
                    .strip_prefix('/')
                    .and_then(|name| self.abouts.iter().find(|(n, _)| n == name))
                    .map(|(_, a)| a.clone())
                    .unwrap_or_default();
                tui::Suggestion { text, about }
            })
            .collect();
        (start, items)
    }
    fn footer(&self, line: &str) -> String {
        if line.is_empty() {
            return BOX_IDLE.into();
        }
        if line.starts_with('/') && !line.contains(' ') {
            return "Tab 补全 · ↑↓ 选择 · 回车 执行 · Esc 收起".into();
        }
        match self.hint_for(line) {
            Some(options) if line.ends_with(' ') => format!("可用参数：{options}"),
            _ => "回车 执行 · Esc 清空 · Ctrl+U 删到行首".into(),
        }
    }
}

const BOX_IDLE: &str = "回车 菜单 · / 命令 · ↑↓ 历史 · Ctrl+D 退出";

pub fn run(mut ctx: Ctx) -> Result<()> {
    let mut slot: Option<Session> = None;
    let history = (!ctx.no_history).then(|| ctx.store.dir.join("history"));
    let mut reader = Reader::new(&ctx, history.as_deref())?;
    println!("东南大学讲座预约 · 交互模式        /help 查看命令");
    if !storage::persistence_available() {
        println!("当前平台仅在内存中保留账号和会话，退出后需重新登录。");
    }
    if !reader.boxed() {
        println!("{}    {KEYS}", status_line(&ctx, &slot));
    }
    let mut interrupted = false;
    loop {
        let line = match reader.read(&status_line(&ctx, &slot))? {
            Read::Line(line) => line,
            Read::Interrupted => {
                if interrupted {
                    break;
                }
                interrupted = true;
                println!("（再按一次 Ctrl+C 退出，或输入 /quit）");
                continue;
            }
            Read::Eof => break,
        };
        interrupted = false;
        let flow = match classify(&line) {
            Err(e) => {
                report(&e);
                continue;
            }
            Ok(Input::Menu) => {
                interactive::run_menu(&mut ctx, &mut Terminal, &mut slot).map(|()| Flow::Continue)
            }
            Ok(Input::Help) => {
                help();
                continue;
            }
            Ok(Input::Quit) => Ok(Flow::Quit),
            Ok(Input::Unknown(word, suggestion)) => {
                match suggestion {
                    Some(s) => println!("未知命令 /{word}，是否想输入 /{s}？"),
                    None => println!("未知命令 /{word}，输入 /help 查看命令。"),
                }
                continue;
            }
            Ok(Input::NotCommand(suggestion)) => {
                match suggestion {
                    Some(s) => println!("命令以 / 开头，是否想输入 /{s}？"),
                    None => println!("命令以 / 开头；回车打开菜单，? 查看帮助。"),
                }
                continue;
            }
            Ok(Input::Command(words)) => {
                // Only recognised commands enter history, never free text.
                reader.add_history(line.trim());
                dispatch(&mut ctx, &mut slot, words)
            }
        };
        match flow {
            Ok(Flow::Quit) => break,
            Ok(Flow::Continue) => {}
            Err(e) => report(&e),
        }
        if let Some(session) = &slot {
            let _ = session.client.save_session();
        }
        tui::set_status(&status_line(&ctx, &slot));
        // The boxed prompt shows the state in its footer; the simple one
        // reprints it above the next prompt.
        if !reader.boxed() {
            println!("\n{}", status_line(&ctx, &slot));
        }
    }
    reader.close();
    if let Some(path) = &history
        && let Err(e) = reader.save(path)
    {
        eprintln!("命令历史保存失败：{e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_respect_quotes() {
        assert_eq!(
            split_words(r#"list --title "【线上】 示例" --campus '九龙湖 校区'"#).unwrap(),
            [
                "list",
                "--title",
                "【线上】 示例",
                "--campus",
                "九龙湖 校区"
            ]
        );
        assert_eq!(
            split_words("list --title “甲 乙”").unwrap(),
            ["list", "--title", "甲 乙"]
        );
        assert_eq!(split_words(r#"set k """#).unwrap(), ["set", "k", ""]);
        assert!(split_words(r#"list --title "open"#).is_err());
    }

    #[test]
    fn input_is_classified_with_suggestions() {
        assert_eq!(classify("  ").unwrap(), Input::Menu);
        assert_eq!(classify("?").unwrap(), Input::Help);
        assert_eq!(classify("exit").unwrap(), Input::Quit);
        assert_eq!(
            classify("/list --json").unwrap(),
            Input::Command(vec!["list".into(), "--json".into()])
        );
        assert_eq!(
            classify("/exit").unwrap(),
            Input::Command(vec!["exit".into()])
        );
        assert_eq!(
            classify("/lst").unwrap(),
            Input::Unknown("lst".into(), Some("list".into()))
        );
        assert_eq!(
            classify("/zzzzzz").unwrap(),
            Input::Unknown("zzzzzz".into(), None)
        );
        assert_eq!(
            classify("list").unwrap(),
            Input::NotCommand(Some("list".into()))
        );
        assert_eq!(classify("hunter2").unwrap(), Input::NotCommand(None));
    }

    #[test]
    fn repl_commands_parse_with_shared_arguments() {
        let line = Line::try_parse_from(["list", "--candidates", "--title", "甲"]).unwrap();
        assert!(matches!(line.command, ReplCommand::List(ref a) if a.candidates));
        let line = Line::try_parse_from(["config", "set", "filter.buffer_minutes", "15"]).unwrap();
        assert!(matches!(
            line.command,
            ReplCommand::Config {
                command: Some(ConfigCommand::Set { .. })
            }
        ));
        assert!(matches!(
            Line::try_parse_from(["config"]).unwrap().command,
            ReplCommand::Config { command: None }
        ));
        assert!(Line::try_parse_from(["list", "--buffer-minutes", "9999"]).is_err());
        Line::command().debug_assert();
    }

    #[test]
    fn book_and_watch_parse_like_subcommands() {
        let line = Line::try_parse_from(["book", "--title", "甲", "--wait-open"]).unwrap();
        let ReplCommand::Book { args } = line.command else {
            panic!("expected book");
        };
        let book = BookLine::try_parse_from(args).unwrap();
        assert!(book.args.wait_open && !book.args.yes);
        assert_eq!(book.args.filter.titles, ["甲"]);
        assert!(matches!(
            Line::try_parse_from(["book"]).unwrap().command,
            ReplCommand::Book { ref args } if args.is_empty()
        ));
        let watch = Line::try_parse_from(["watch", "--interval", "10s", "--exit-on-open"]).unwrap();
        assert!(matches!(watch.command, ReplCommand::Watch(ref w) if w.exit_on_open));
        BookLine::command().debug_assert();
    }

    #[test]
    fn history_file_round_trips_rustyline_format() {
        let lines = vec![
            "/config set ocr.model E:\\m.onnx".to_owned(),
            "/list".to_owned(),
        ];
        let text = format_history(&lines);
        assert!(text.starts_with("#V2\n"));
        assert!(text.contains("E:\\\\m.onnx"));
        assert_eq!(parse_history(&text), lines);
    }

    #[test]
    fn box_assist_describes_commands() {
        use tui::Assist;
        let h = ReplHelper::new();
        let (start, items) = h.suggest("/li");
        assert_eq!(start, 0);
        assert_eq!(items[0].text, "/list");
        assert_eq!(items[0].about, "只读列出讲座");
        assert!(h.footer("").contains("Ctrl+D"));
        assert!(h.footer("/list ").starts_with("可用参数"));
    }

    #[test]
    fn inline_hints_show_shortcuts_commands_and_options() {
        let h = ReplHelper::new();
        assert!(h.hint_for("").unwrap().contains("Ctrl+D 退出"));
        assert_eq!(h.hint_for("/li").unwrap(), "st  只读列出讲座");
        assert!(h.hint_for("/list ").unwrap().starts_with("--title"));
        let after = h.hint_for("/list --title 甲 ").unwrap();
        assert!(!after.contains("--title"));
        assert!(h.hint_for("/config ").unwrap().contains("set"));
        assert!(h.hint_for("/list --tit").is_none());
        assert!(h.hint_for("hello").is_none());
        assert!(h.hint_for("/zzz").is_none());
    }

    #[test]
    fn completion_covers_commands_flags_and_keys() {
        let h = ReplHelper::new();
        assert_eq!(h.candidates("/book --wait-o").1, ["--wait-open"]);
        assert_eq!(h.candidates("/li"), (0, vec!["/list".into()]));
        let (start, found) = h.candidates("/list --cand");
        assert_eq!(start, 6);
        assert_eq!(found, ["--candidates"]);
        let (_, found) = h.candidates("/config set filter.buf");
        assert_eq!(found, ["filter.buffer_minutes"]);
        let (_, found) = h.candidates("/config se");
        assert_eq!(found, ["set"]);
        let (_, found) = h.candidates("/config set filter.titles --pu");
        assert_eq!(found, ["--push"]);
        assert!(h.candidates("plain text").1.is_empty());
    }
}
