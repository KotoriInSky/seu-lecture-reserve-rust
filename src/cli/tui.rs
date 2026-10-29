//! Claude Code–style prompt: a bordered input box, a suggestion popup under
//! it and a footer with shortcuts and status. It draws inline (no alternate
//! screen) and redraws its block in place on every key, so earlier output
//! keeps scrolling above it. Editing and layout are pure and unit-tested;
//! only [`Editor::read_line`] touches the terminal.
use crossterm::{
    cursor,
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{self, Clear, ClearType},
};
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// One entry of the popup under the input box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Text that replaces the word being typed.
    pub text: String,
    /// Short description shown next to it.
    pub about: String,
}

/// Context the prompt needs from the REPL.
pub trait Assist {
    /// Suggestions for `before` (the text left of the cursor): the byte
    /// offset where the replaced word starts, and the candidates.
    fn suggest(&self, before: &str) -> (usize, Vec<Suggestion>);
    /// Left side of the footer for the current input.
    fn footer(&self, line: &str) -> String;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Continue,
    Submit(String),
    /// Ctrl+C on an empty line.
    Interrupt,
    /// Ctrl+D on an empty line.
    Eof,
    ClearScreen,
}

const POPUP_ROWS: usize = 6;

#[derive(Debug, Default)]
pub struct State {
    chars: Vec<char>,
    cursor: usize,
    pub history: Vec<String>,
    /// Position while browsing history; `None` when editing a fresh line.
    hist_index: Option<usize>,
    /// Line being edited before history browsing started.
    draft: String,
    selected: usize,
    /// Esc hides the popup until the text changes.
    dismissed: bool,
}

impl State {
    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }
    fn before_cursor(&self) -> String {
        self.chars[..self.cursor].iter().collect()
    }
    fn set_text(&mut self, text: &str) {
        self.chars = text.chars().collect();
        self.cursor = self.chars.len();
    }
    /// Start a new line, keeping history.
    pub fn reset(&mut self) {
        self.chars.clear();
        self.cursor = 0;
        self.hist_index = None;
        self.draft.clear();
        self.edited();
    }
    fn edited(&mut self) {
        self.selected = 0;
        self.dismissed = false;
    }
    pub fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            self.chars.insert(self.cursor, c);
            self.cursor += 1;
        }
        self.hist_index = None;
        self.edited();
    }

    /// Popup items, if the popup should be visible now.
    pub fn popup(&self, assist: &dyn Assist) -> Option<(usize, Vec<Suggestion>)> {
        if self.dismissed || self.chars.is_empty() {
            return None;
        }
        let (start, items) = assist.suggest(&self.before_cursor());
        let word = &self.before_cursor()[start..];
        // Nothing to offer once the word is already complete and unique.
        if items.is_empty() || (items.len() == 1 && items[0].text == word) {
            return None;
        }
        Some((start, items))
    }

    /// Replace the word being typed with the selected suggestion.
    fn accept(&mut self, start: usize, item: &Suggestion) {
        let before = self.before_cursor();
        let start_chars = before[..start].chars().count();
        self.chars
            .splice(start_chars..self.cursor, item.text.chars());
        self.cursor = start_chars + item.text.chars().count();
        if self.chars.get(self.cursor) != Some(&' ') {
            self.chars.insert(self.cursor, ' ');
        }
        self.cursor += 1;
        self.edited();
    }

    fn history_step(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let next = match (self.hist_index, older) {
            (None, true) => {
                self.draft = self.text();
                Some(self.history.len() - 1)
            }
            (None, false) => return,
            (Some(0), true) => Some(0),
            (Some(i), true) => Some(i - 1),
            (Some(i), false) if i + 1 < self.history.len() => Some(i + 1),
            (Some(_), false) => None,
        };
        self.hist_index = next;
        let text = match next {
            Some(i) => self.history[i].clone(),
            None => std::mem::take(&mut self.draft),
        };
        self.set_text(&text);
        self.edited();
    }

    fn delete_word_before(&mut self) {
        let mut start = self.cursor;
        while start > 0 && self.chars[start - 1] == ' ' {
            start -= 1;
        }
        while start > 0 && self.chars[start - 1] != ' ' {
            start -= 1;
        }
        self.chars.drain(start..self.cursor);
        self.cursor = start;
        self.edited();
    }

    pub fn handle(&mut self, key: KeyEvent, assist: &dyn Assist) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::Continue;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let popup = self.popup(assist);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if self.chars.is_empty() {
                    return Action::Interrupt;
                }
                self.reset();
            }
            KeyCode::Char('d') if ctrl => {
                if self.chars.is_empty() {
                    return Action::Eof;
                }
                if self.cursor < self.chars.len() {
                    self.chars.remove(self.cursor);
                    self.edited();
                }
            }
            KeyCode::Char('l') if ctrl => return Action::ClearScreen,
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.chars.len(),
            KeyCode::Char('u') if ctrl => {
                self.chars.drain(..self.cursor);
                self.cursor = 0;
                self.edited();
            }
            KeyCode::Char('k') if ctrl => {
                self.chars.truncate(self.cursor);
                self.edited();
            }
            KeyCode::Char('w') if ctrl => self.delete_word_before(),
            KeyCode::Char(c) if !ctrl => {
                let mut buf = [0u8; 4];
                self.insert(c.encode_utf8(&mut buf));
            }
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.chars.len(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.chars.len()),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.chars.remove(self.cursor);
                self.edited();
            }
            KeyCode::Delete if self.cursor < self.chars.len() => {
                self.chars.remove(self.cursor);
                self.edited();
            }
            KeyCode::Esc => {
                if popup.is_some() {
                    self.dismissed = true;
                } else {
                    self.reset();
                }
            }
            KeyCode::Up | KeyCode::Down => match popup {
                Some((_, items)) => {
                    let n = items.len();
                    self.selected = if key.code == KeyCode::Up {
                        (self.selected + n - 1) % n
                    } else {
                        (self.selected + 1) % n
                    };
                }
                None => self.history_step(key.code == KeyCode::Up),
            },
            KeyCode::Tab => {
                if let Some((start, items)) = popup {
                    let item = items[self.selected.min(items.len() - 1)].clone();
                    self.accept(start, &item);
                }
            }
            KeyCode::Enter => {
                // A command name still being typed: take the highlighted one.
                if let Some((start, items)) = popup
                    && !self.text().contains(' ')
                {
                    let item = items[self.selected.min(items.len() - 1)].clone();
                    self.accept(start, &item);
                }
                return Action::Submit(self.text().trim().to_owned());
            }
            _ => {}
        }
        Action::Continue
    }
}

/// Text of one screen row plus how to paint it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Question shown above a panel.
    Title(String),
    Border(String),
    /// `prefix` is the box edge and prompt, `text` the visible input.
    Input {
        prefix: String,
        text: String,
        suffix: String,
        /// `text` is an example placeholder, painted dim.
        ghost: bool,
    },
    Popup {
        text: String,
        selected: bool,
    },
    Footer(String),
}
impl Row {
    #[cfg(test)]
    pub fn plain(&self) -> String {
        match self {
            Row::Title(s) | Row::Border(s) | Row::Footer(s) => s.clone(),
            Row::Input {
                prefix,
                text,
                suffix,
                ..
            } => format!("{prefix}{text}{suffix}"),
            Row::Popup { text, .. } => text.clone(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub rows: Vec<Row>,
    /// Row index and display column where the terminal cursor goes.
    pub cursor: (usize, usize),
}

fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Cut `s` to at most `max` columns, marking the cut with `…`.
pub fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > max {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

fn pad(s: &str, cols: usize) -> String {
    format!("{s}{}", " ".repeat(cols.saturating_sub(width(s))))
}

const PROMPT_MARK: &str = "> ";

/// Lay out the prompt block for a terminal `cols` wide.
pub fn layout(state: &State, assist: &dyn Assist, status: &str, cols: usize) -> Frame {
    // Leave the last column free so no row triggers an automatic wrap.
    let w = cols.saturating_sub(1).max(20);
    let inner = w - 4; // "│ " … " │"
    let field = inner - width(PROMPT_MARK);
    // Scroll horizontally so the cursor stays inside the field.
    let widths: Vec<usize> = state.chars.iter().map(|c| c.width().unwrap_or(0)).collect();
    let mut start = 0;
    while widths[start..state.cursor].iter().sum::<usize>() > field.saturating_sub(1) {
        start += 1;
    }
    let mut visible = String::new();
    let mut used = 0;
    for (c, cw) in state.chars[start..].iter().zip(&widths[start..]) {
        if used + cw > field {
            break;
        }
        visible.push(*c);
        used += cw;
    }
    let cursor_col = 2 + width(PROMPT_MARK) + widths[start..state.cursor].iter().sum::<usize>();
    let mut rows = vec![
        Row::Border(format!("╭{}╮", "─".repeat(w - 2))),
        Row::Input {
            prefix: format!("│ {PROMPT_MARK}"),
            text: pad(&visible, field),
            suffix: " │".into(),
            ghost: false,
        },
        Row::Border(format!("╰{}╯", "─".repeat(w - 2))),
    ];
    if let Some((_, items)) = state.popup(assist) {
        let selected = state.selected.min(items.len() - 1);
        let first = selected.saturating_sub(POPUP_ROWS - 1);
        let label_w = items
            .iter()
            .map(|i| width(&i.text))
            .max()
            .unwrap_or(0)
            .min(w / 2);
        for (i, item) in items.iter().enumerate().skip(first).take(POPUP_ROWS) {
            let mark = if i == selected { "› " } else { "  " };
            let text = format!(
                "  {mark}{}  {}",
                pad(&truncate(&item.text, label_w), label_w),
                item.about
            );
            rows.push(Row::Popup {
                text: truncate(text.trim_end(), w),
                selected: i == selected,
            });
        }
        if items.len() > POPUP_ROWS {
            rows.push(Row::Popup {
                text: format!("    （共 {} 项，↑↓ 选择）", items.len()),
                selected: false,
            });
        }
    }
    let left = format!("  {}", assist.footer(&state.text()));
    if width(&left) + width(status) + 2 <= w {
        let gap = " ".repeat(w - width(&left) - width(status));
        rows.push(Row::Footer(format!("{left}{gap}{status}")));
    } else {
        // Too narrow for one line: shortcuts first, status underneath.
        rows.push(Row::Footer(truncate(&left, w)));
        if !status.is_empty() {
            rows.push(Row::Footer(truncate(&format!("  {status}"), w)));
        }
    }
    Frame {
        rows,
        cursor: (1, cursor_col),
    }
}

/// Restores the terminal even if reading fails or panics.
struct RawGuard;
impl RawGuard {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let _ = crossterm::execute!(io::stdout(), EnableBracketedPaste);
        Ok(Self)
    }
}
impl Drop for RawGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }
}

pub enum ReadResult {
    Line(String),
    Interrupted,
    Eof,
}

static REGION_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Give the whole screen back to scrolling. Safe to call from any exit path,
/// including the Ctrl+C handler; does nothing if no region is set.
pub fn restore_terminal() {
    if REGION_ACTIVE.swap(false, Ordering::SeqCst) {
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[r");
        let _ = crossterm::execute!(out, cursor::Show);
        let _ = out.flush();
    }
}

/// How many lines the content must scroll so `need` bottom rows can be
/// reserved while the next output line (`content_row`) stays visible.
pub fn scroll_needed(rows: u16, reserved: u16, need: u16, content_row: u16) -> u16 {
    if need <= reserved {
        return 0;
    }
    let region_end = rows.saturating_sub(need); // first reserved row after growing
    (content_row + 1).saturating_sub(region_end)
}

/// The bottom rows owned by the prompt. Everything above is a terminal
/// scroll region (DECSTBM): output scrolls there while the block stays put.
/// Shared so menus and questions can use the same area as the input box.
struct Screen {
    active: bool,
    color: bool,
    /// Bottom rows currently reserved.
    reserved: u16,
    /// Where the next line of normal output goes (column, row).
    content: (u16, u16),
    status: String,
}
static SCREEN: Mutex<Screen> = Mutex::new(Screen {
    active: false,
    color: false,
    reserved: 0,
    content: (0, 0),
    status: String::new(),
});

fn screen() -> std::sync::MutexGuard<'static, Screen> {
    SCREEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// True while the REPL owns the bottom of the screen; prompts then render
/// there instead of inline.
pub fn active() -> bool {
    screen().active
}

/// Status text shown at the right of every footer.
pub fn set_status(status: &str) {
    screen().status = status.to_owned();
}

fn cols() -> usize {
    terminal::size().map(|(c, _)| c as usize).unwrap_or(80)
}

impl Screen {
    fn dim(&self, out: &mut impl Write, s: &str) -> io::Result<()> {
        if self.color {
            queue!(
                out,
                SetForegroundColor(Color::DarkGrey),
                Print(s),
                ResetColor
            )
        } else {
            queue!(out, Print(s))
        }
    }

    fn accent(&self, out: &mut impl Write, s: &str, bold: bool) -> io::Result<()> {
        if !self.color {
            return queue!(out, Print(s));
        }
        queue!(out, SetForegroundColor(Color::Cyan))?;
        if bold {
            queue!(out, SetAttribute(Attribute::Bold))?;
        }
        queue!(out, Print(s), SetAttribute(Attribute::Reset), ResetColor)
    }

    fn paint(&self, out: &mut impl Write, row: &Row) -> io::Result<()> {
        match row {
            Row::Title(s) => {
                if self.color {
                    queue!(
                        out,
                        SetAttribute(Attribute::Bold),
                        Print(s),
                        SetAttribute(Attribute::Reset)
                    )
                } else {
                    queue!(out, Print(s))
                }
            }
            Row::Border(s) | Row::Footer(s) => self.dim(out, s),
            Row::Input {
                prefix,
                text,
                suffix,
                ghost,
            } => {
                let (edge, mark) = prefix.split_at(prefix.len() - PROMPT_MARK.len());
                self.dim(out, edge)?;
                self.accent(out, mark, false)?;
                if *ghost {
                    self.dim(out, text)?;
                } else {
                    queue!(out, Print(text))?;
                }
                self.dim(out, suffix)
            }
            Row::Popup { text, selected } => {
                if *selected {
                    self.accent(out, text, true)
                } else {
                    self.dim(out, text)
                }
            }
        }
    }

    /// Reserve `need` bottom rows: scroll content up first if it would be
    /// covered, then shrink the scroll region to the rows above.
    fn reserve(&mut self, out: &mut impl Write, need: u16, rows: u16) -> io::Result<()> {
        let need = need.min(rows.saturating_sub(1));
        let scroll = scroll_needed(rows, self.reserved, need, self.content.1);
        if scroll > 0 {
            let last = rows.saturating_sub(self.reserved).saturating_sub(1);
            queue!(out, cursor::MoveTo(0, last))?;
            for _ in 0..scroll {
                queue!(out, Print("\n"))?;
            }
            self.content.1 = self.content.1.saturating_sub(scroll);
        }
        // DECSTBM is 1-based and homes the cursor; the caller repositions it.
        write!(out, "\x1b[1;{}r", rows - need)?;
        REGION_ACTIVE.store(true, Ordering::SeqCst);
        // Rows given back to the region still show the old block.
        let clear_from = rows - need.max(self.reserved).min(rows);
        queue!(
            out,
            cursor::MoveTo(0, clear_from),
            Clear(ClearType::FromCursorDown)
        )?;
        self.reserved = need;
        Ok(())
    }

    /// Draw `frame` in the bottom rows. With `cursor_in_block` the visible
    /// cursor sits in the block; otherwise it is hidden and parked where
    /// output continues, so the user only ever sees it at the bottom.
    fn render(&mut self, frame: &Frame, cursor_in_block: bool) -> io::Result<()> {
        let (_, rows) = terminal::size().unwrap_or((80, 24));
        let mut out = io::stdout().lock();
        self.reserve(&mut out, frame.rows.len() as u16, rows)?;
        let top = rows - self.reserved;
        for (i, row) in frame.rows.iter().take(self.reserved as usize).enumerate() {
            queue!(out, cursor::MoveTo(0, top + i as u16))?;
            self.paint(&mut out, row)?;
        }
        if cursor_in_block {
            queue!(
                out,
                cursor::MoveTo(frame.cursor.1 as u16, top + frame.cursor.0 as u16),
                cursor::Show
            )?;
        } else {
            queue!(
                out,
                cursor::Hide,
                cursor::MoveTo(self.content.0, self.content.1)
            )?;
        }
        out.flush()
    }

    /// Output may have moved the (hidden) cursor since the last draw.
    fn sync_content(&mut self) {
        if let Ok(pos) = cursor::position() {
            self.content = if pos.0 == 0 { pos } else { (0, pos.1 + 1) };
        }
    }

    /// Write one line into the content area and remember where output continues.
    fn echo(&mut self, mark: &str, line: &str) -> io::Result<()> {
        {
            let mut out = io::stdout().lock();
            queue!(out, cursor::MoveTo(self.content.0, self.content.1))?;
            self.accent(&mut out, mark, false)?;
            queue!(out, Print(line), Print("\r\n"))?;
            out.flush()?;
        }
        if let Ok(pos) = cursor::position() {
            self.content = pos;
        }
        Ok(())
    }

    /// The empty input box with a footer, shown while nothing is being asked.
    fn idle(&mut self, footer: &'static str) -> io::Result<()> {
        let status = self.status.clone();
        let frame = layout(&State::default(), &Fixed(footer), &status, cols());
        self.render(&frame, false)
    }
}

/// The REPL input box pinned to the bottom of the screen.
pub struct Editor {
    pub state: State,
}
impl Editor {
    pub fn new(history: Vec<String>, color: bool) -> Self {
        let mut s = screen();
        s.active = true;
        s.color = color;
        Self {
            state: State {
                history,
                ..State::default()
            },
        }
    }

    fn draw(&self, s: &mut Screen, assist: &dyn Assist) -> io::Result<()> {
        let status = s.status.clone();
        let frame = layout(&self.state, assist, &status, cols());
        s.render(&frame, true)
    }

    pub fn read_line(&mut self, assist: &dyn Assist, status: &str) -> io::Result<ReadResult> {
        self.state.reset();
        let mut s = screen();
        s.status = status.to_owned();
        s.sync_content();
        let _raw = RawGuard::enter()?;
        self.draw(&mut s, assist)?;
        loop {
            let action = match event::read()? {
                Event::Key(key) => self.state.handle(key, assist),
                Event::Paste(text) => {
                    self.state.insert(&text.replace(['\r', '\n'], " "));
                    Action::Continue
                }
                Event::Resize(..) => {
                    // Start over on the new size: whole-screen region, then reserve again.
                    s.reserved = 0;
                    write!(io::stdout(), "\x1b[r")?;
                    Action::Continue
                }
                _ => continue,
            };
            match action {
                Action::Continue => self.draw(&mut s, assist)?,
                Action::ClearScreen => {
                    crossterm::execute!(io::stdout(), Clear(ClearType::All), cursor::MoveTo(0, 0))?;
                    s.content = (0, 0);
                    self.draw(&mut s, assist)?;
                }
                Action::Submit(line) => {
                    s.echo(PROMPT_MARK, &line)?;
                    s.idle("执行中 · 输出在上方滚动")?;
                    return Ok(ReadResult::Line(line));
                }
                Action::Interrupt => {
                    s.idle("")?;
                    return Ok(ReadResult::Interrupted);
                }
                Action::Eof => {
                    s.idle("")?;
                    return Ok(ReadResult::Eof);
                }
            }
        }
    }

    /// Remove the block and restore normal scrolling.
    pub fn close(&mut self) {
        let mut s = screen();
        if !s.active {
            return;
        }
        s.active = false;
        restore_terminal();
        if s.reserved > 0 {
            let (_, rows) = terminal::size().unwrap_or((80, 24));
            let _ = crossterm::execute!(
                io::stdout(),
                cursor::MoveTo(0, rows - s.reserved),
                Clear(ClearType::FromCursorDown),
                cursor::MoveTo(s.content.0, s.content.1),
                cursor::Show
            );
            s.reserved = 0;
        }
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.close();
    }
}

/// Footer-only assist for blocks that offer no suggestions.
struct Fixed(&'static str);
impl Assist for Fixed {
    fn suggest(&self, before: &str) -> (usize, Vec<Suggestion>) {
        (before.len(), vec![])
    }
    fn footer(&self, _: &str) -> String {
        self.0.into()
    }
}

/// Outcome of one key in a question panel.
pub enum Answer<T> {
    Pending,
    Done(T),
    Back,
}

/// A question asked in the bottom area: menus, text, yes/no.
pub trait Panel {
    type Out;
    fn frame(&self, status: &str, cols: usize) -> Frame;
    fn key(&mut self, key: KeyEvent) -> Answer<Self::Out>;
    /// Line left in the output area after answering.
    fn echo(&self, out: &Self::Out) -> String;
    /// The cursor shows only where text is typed.
    fn shows_cursor(&self) -> bool {
        false
    }
}

/// Ask `panel` in the bottom area. `None` means Esc / Ctrl+C (go back).
pub fn ask<P: Panel>(panel: &mut P) -> io::Result<Option<P::Out>> {
    let mut s = screen();
    s.sync_content();
    let _raw = RawGuard::enter()?;
    loop {
        let status = s.status.clone();
        let frame = panel.frame(&status, cols());
        s.render(&frame, panel.shows_cursor())?;
        let key = match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => key,
            Event::Resize(..) => {
                s.reserved = 0;
                write!(io::stdout(), "\x1b[r")?;
                continue;
            }
            _ => continue,
        };
        match panel.key(key) {
            Answer::Pending => {}
            Answer::Done(out) => {
                let line = panel.echo(&out);
                s.echo("✔ ", &line)?;
                s.idle("执行中 · 输出在上方滚动")?;
                return Ok(Some(out));
            }
            Answer::Back => {
                s.idle("执行中 · 输出在上方滚动")?;
                return Ok(None);
            }
        }
    }
}

fn is_back(key: &KeyEvent) -> bool {
    key.code == KeyCode::Esc
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

fn footer_row(left: &str, status: &str, w: usize) -> Vec<Row> {
    let left = format!("  {left}");
    if width(&left) + width(status) + 2 <= w {
        let gap = " ".repeat(w - width(&left) - width(status));
        vec![Row::Footer(format!("{left}{gap}{status}"))]
    } else if status.is_empty() {
        vec![Row::Footer(truncate(&left, w))]
    } else {
        vec![
            Row::Footer(truncate(&left, w)),
            Row::Footer(truncate(&format!("  {status}"), w)),
        ]
    }
}

const LIST_ROWS: usize = 8;

/// Rows for a scrolling list with the highlighted entry kept in view.
fn list_rows(labels: &[String], selected: usize, w: usize) -> Vec<Row> {
    let first = selected.saturating_sub(LIST_ROWS - 1);
    let mut rows: Vec<Row> = labels
        .iter()
        .enumerate()
        .skip(first)
        .take(LIST_ROWS)
        .map(|(i, label)| Row::Popup {
            text: truncate(
                &format!("  {} {label}", if i == selected { "›" } else { " " }),
                w,
            ),
            selected: i == selected,
        })
        .collect();
    if labels.len() > LIST_ROWS {
        rows.push(Row::Footer(format!(
            "    （第 {}/{} 项）",
            selected + 1,
            labels.len()
        )));
    }
    rows
}

pub struct SelectPanel {
    pub message: String,
    pub options: Vec<String>,
    pub selected: usize,
}
impl Panel for SelectPanel {
    type Out = usize;
    fn frame(&self, status: &str, cols: usize) -> Frame {
        let w = cols.saturating_sub(1).max(20);
        let mut rows = vec![Row::Title(truncate(&format!("? {}", self.message), w))];
        rows.extend(list_rows(&self.options, self.selected, w));
        rows.extend(footer_row(
            "↑↓ 移动 · 回车 确认 · Esc 返回上一级",
            status,
            w,
        ));
        Frame {
            rows,
            cursor: (0, 0),
        }
    }
    fn key(&mut self, key: KeyEvent) -> Answer<usize> {
        let n = self.options.len().max(1);
        match key.code {
            _ if is_back(&key) => Answer::Back,
            KeyCode::Up => {
                self.selected = (self.selected + n - 1) % n;
                Answer::Pending
            }
            KeyCode::Down | KeyCode::Tab => {
                self.selected = (self.selected + 1) % n;
                Answer::Pending
            }
            KeyCode::Home => {
                self.selected = 0;
                Answer::Pending
            }
            KeyCode::End => {
                self.selected = n - 1;
                Answer::Pending
            }
            KeyCode::Enter if !self.options.is_empty() => Answer::Done(self.selected),
            _ => Answer::Pending,
        }
    }
    fn echo(&self, out: &usize) -> String {
        format!("{} {}", self.message, self.options[*out])
    }
}

pub struct MultiPanel {
    pub message: String,
    pub options: Vec<String>,
    pub checked: Vec<bool>,
    pub selected: usize,
}
impl MultiPanel {
    pub fn new(message: &str, options: &[String], defaults: &[usize]) -> Self {
        Self {
            message: message.to_owned(),
            options: options.to_vec(),
            checked: (0..options.len()).map(|i| defaults.contains(&i)).collect(),
            selected: 0,
        }
    }
}
impl Panel for MultiPanel {
    type Out = Vec<usize>;
    fn frame(&self, status: &str, cols: usize) -> Frame {
        let w = cols.saturating_sub(1).max(20);
        let count = self.checked.iter().filter(|c| **c).count();
        let mut rows = vec![Row::Title(truncate(
            &format!("? {}（已选 {count} 项）", self.message),
            w,
        ))];
        let labels: Vec<_> = self
            .options
            .iter()
            .zip(&self.checked)
            .map(|(o, c)| format!("[{}] {o}", if *c { "x" } else { " " }))
            .collect();
        rows.extend(list_rows(&labels, self.selected, w));
        rows.extend(footer_row(
            "↑↓ 移动 · 空格 勾选 · a 全选/全不选 · 回车 继续 · Esc 返回",
            status,
            w,
        ));
        Frame {
            rows,
            cursor: (0, 0),
        }
    }
    fn key(&mut self, key: KeyEvent) -> Answer<Vec<usize>> {
        let n = self.options.len().max(1);
        match key.code {
            _ if is_back(&key) => return Answer::Back,
            KeyCode::Up => self.selected = (self.selected + n - 1) % n,
            KeyCode::Down | KeyCode::Tab => self.selected = (self.selected + 1) % n,
            KeyCode::Char(' ') if !self.checked.is_empty() => {
                self.checked[self.selected] = !self.checked[self.selected]
            }
            KeyCode::Char('a') => {
                let all = self.checked.iter().all(|c| *c);
                self.checked.iter_mut().for_each(|c| *c = !all);
            }
            KeyCode::Enter => {
                return Answer::Done(
                    self.checked
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| **c)
                        .map(|(i, _)| i)
                        .collect(),
                );
            }
            _ => {}
        }
        Answer::Pending
    }
    fn echo(&self, out: &Vec<usize>) -> String {
        format!("{} 已选 {} 项", self.message, out.len())
    }
}

pub struct ConfirmPanel {
    pub message: String,
    pub yes: bool,
}
impl Panel for ConfirmPanel {
    type Out = bool;
    fn frame(&self, status: &str, cols: usize) -> Frame {
        let w = cols.saturating_sub(1).max(20);
        let mut rows = vec![Row::Title(truncate(&format!("? {}", self.message), w))];
        rows.extend(list_rows(
            &["是".to_owned(), "否".to_owned()],
            usize::from(!self.yes),
            w,
        ));
        rows.extend(footer_row(
            "y 是 · n 否 · ↑↓ 切换 · 回车 确认 · Esc 返回",
            status,
            w,
        ));
        Frame {
            rows,
            cursor: (0, 0),
        }
    }
    fn key(&mut self, key: KeyEvent) -> Answer<bool> {
        match key.code {
            _ if is_back(&key) => Answer::Back,
            KeyCode::Char('y' | 'Y') => Answer::Done(true),
            KeyCode::Char('n' | 'N') => Answer::Done(false),
            KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                self.yes = !self.yes;
                Answer::Pending
            }
            KeyCode::Enter => Answer::Done(self.yes),
            _ => Answer::Pending,
        }
    }
    fn echo(&self, out: &bool) -> String {
        format!("{} {}", self.message, if *out { "是" } else { "否" })
    }
}

pub struct TextPanel {
    pub message: String,
    pub example: String,
    pub secret: bool,
    pub state: State,
}
impl TextPanel {
    pub fn new(message: &str, initial: &str, example: &str, secret: bool) -> Self {
        let mut state = State::default();
        state.insert(initial);
        Self {
            message: message.to_owned(),
            example: example.to_owned(),
            secret,
            state,
        }
    }
}
impl Panel for TextPanel {
    type Out = String;
    fn frame(&self, status: &str, cols: usize) -> Frame {
        let w = cols.saturating_sub(1).max(20);
        // Reuse the input box layout, then mask or ghost its text.
        let mut shown = State::default();
        if self.secret {
            shown.insert(&"•".repeat(self.state.chars.len()));
        } else {
            shown.insert(&self.state.text());
        }
        shown.cursor = self.state.cursor;
        let mut frame = layout(&shown, &Fixed(""), "", cols);
        frame.rows.pop(); // the layout's own footer
        if self.state.chars.is_empty()
            && !self.example.is_empty()
            && let Some(Row::Input { text, ghost, .. }) = frame.rows.get_mut(1)
        {
            {
                let field = width(text);
                *text = pad(&truncate(&self.example, field), field);
                *ghost = true;
            }
        }
        frame
            .rows
            .insert(0, Row::Title(truncate(&format!("? {}", self.message), w)));
        frame.cursor.0 += 1;
        let keys = if self.example.is_empty() {
            "回车 确认 · Esc 返回上一级".to_owned()
        } else {
            format!("例：{} · 回车 确认 · Esc 返回", self.example)
        };
        frame.rows.extend(footer_row(&keys, status, w));
        frame
    }
    fn key(&mut self, key: KeyEvent) -> Answer<String> {
        if key.kind == KeyEventKind::Release {
            return Answer::Pending;
        }
        if is_back(&key) {
            return Answer::Back;
        }
        if key.code == KeyCode::Enter {
            return Answer::Done(self.state.text());
        }
        // History and suggestions do not apply to answers.
        if matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Tab) {
            return Answer::Pending;
        }
        self.state.handle(key, &Fixed(""));
        Answer::Pending
    }
    fn echo(&self, out: &String) -> String {
        let shown = if self.secret {
            "•".repeat(out.chars().count().min(8))
        } else {
            out.clone()
        };
        format!("{} {shown}", self.message)
    }
    fn shows_cursor(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;
    impl Assist for Fake {
        fn suggest(&self, before: &str) -> (usize, Vec<Suggestion>) {
            let all = [
                ("/list", "只读列出讲座"),
                ("/login", "登录"),
                ("/logout", "登出"),
            ];
            match before.strip_prefix('/') {
                Some(rest) if !rest.contains(' ') => (
                    0,
                    all.iter()
                        .filter(|(n, _)| n[1..].starts_with(rest))
                        .map(|(n, a)| Suggestion {
                            text: (*n).into(),
                            about: (*a).into(),
                        })
                        .collect(),
                ),
                _ => (before.len(), vec![]),
            }
        }
        fn footer(&self, line: &str) -> String {
            if line.is_empty() {
                "回车 菜单".into()
            } else {
                String::new()
            }
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn typed(s: &str) -> State {
        let mut st = State::default();
        for c in s.chars() {
            st.handle(key(KeyCode::Char(c)), &Fake);
        }
        st
    }

    #[test]
    fn popup_filters_selects_and_completes() {
        let mut st = typed("/lo");
        let (_, items) = st.popup(&Fake).unwrap();
        assert_eq!(items.len(), 2);
        st.handle(key(KeyCode::Down), &Fake);
        st.handle(key(KeyCode::Tab), &Fake);
        assert_eq!(st.text(), "/logout ");
        assert!(st.popup(&Fake).is_none());
    }

    #[test]
    fn enter_takes_the_highlighted_command() {
        let mut st = typed("/li");
        assert_eq!(
            st.handle(key(KeyCode::Enter), &Fake),
            Action::Submit("/list".into())
        );
    }

    #[test]
    fn esc_hides_popup_then_clears_line() {
        let mut st = typed("/l");
        st.handle(key(KeyCode::Esc), &Fake);
        assert!(st.popup(&Fake).is_none());
        assert_eq!(st.text(), "/l");
        st.handle(key(KeyCode::Esc), &Fake);
        assert_eq!(st.text(), "");
    }

    #[test]
    fn ctrl_c_clears_then_interrupts_and_ctrl_d_ends() {
        let mut st = typed("abc");
        assert_eq!(st.handle(ctrl('c'), &Fake), Action::Continue);
        assert_eq!(st.text(), "");
        assert_eq!(st.handle(ctrl('c'), &Fake), Action::Interrupt);
        assert_eq!(st.handle(ctrl('d'), &Fake), Action::Eof);
    }

    #[test]
    fn editing_keys_and_history() {
        let mut st = typed("/config set a b");
        st.handle(ctrl('w'), &Fake);
        assert_eq!(st.text(), "/config set a ");
        st.handle(key(KeyCode::Home), &Fake);
        st.handle(key(KeyCode::Delete), &Fake);
        assert_eq!(st.text(), "config set a ");
        st.handle(ctrl('k'), &Fake);
        assert_eq!(st.text(), "");
        st.history = vec!["/list".into(), "/book".into()];
        st.insert("草稿");
        st.handle(key(KeyCode::Up), &Fake);
        assert_eq!(st.text(), "/book");
        st.handle(key(KeyCode::Up), &Fake);
        assert_eq!(st.text(), "/list");
        st.handle(key(KeyCode::Down), &Fake);
        st.handle(key(KeyCode::Down), &Fake);
        assert_eq!(st.text(), "草稿");
    }

    #[test]
    fn release_events_are_ignored() {
        let mut st = State::default();
        let mut k = key(KeyCode::Char('x'));
        k.kind = KeyEventKind::Release;
        st.handle(k, &Fake);
        assert_eq!(st.text(), "");
    }

    #[test]
    fn layout_draws_box_popup_and_footer_within_width() {
        let st = typed("/lo");
        let frame = layout(&st, &Fake, "[已登录]", 40);
        let plain: Vec<_> = frame.rows.iter().map(Row::plain).collect();
        assert!(plain[0].starts_with('╭') && plain[0].ends_with('╮'));
        assert!(plain[1].starts_with("│ > /lo"));
        assert!(plain[2].starts_with('╰'));
        assert!(plain[3].contains("› /login"));
        assert!(plain[4].contains("/logout"));
        assert!(plain.last().unwrap().ends_with("[已登录]"));
        for row in &plain {
            assert!(width(row) <= 39, "{row:?} is {} wide", width(row));
        }
        assert_eq!(frame.cursor, (1, 2 + 2 + 3));
    }

    #[test]
    fn wide_input_scrolls_and_cursor_counts_columns() {
        let st = typed(&"讲座".repeat(20));
        let frame = layout(&st, &Fake, "", 30);
        let Row::Input { text, .. } = &frame.rows[1] else {
            panic!("expected input row");
        };
        assert!(width(text) <= 30 - 1 - 4 - 2);
        assert!(frame.cursor.1 <= 29);
        let empty = layout(&State::default(), &Fake, "[未登录]", 60);
        assert!(empty.rows.last().unwrap().plain().contains("回车 菜单"));
    }

    #[test]
    fn content_scrolls_only_when_the_block_would_cover_it() {
        // 30 rows, output ends near the top: plenty of room, no scroll.
        assert_eq!(scroll_needed(30, 0, 5, 3), 0);
        // Output reaches the bottom: scroll exactly enough to keep it visible.
        assert_eq!(scroll_needed(30, 0, 5, 29), 5);
        // Popup grows the block from 5 to 9 rows under a full region.
        assert_eq!(scroll_needed(30, 5, 9, 24), 4);
        // Shrinking never scrolls.
        assert_eq!(scroll_needed(30, 9, 5, 20), 0);
    }

    #[test]
    fn narrow_footer_moves_status_to_its_own_line() {
        let frame = layout(
            &State::default(),
            &Fake,
            "[会话已保存] [代理:开] [OCR:就绪]",
            40,
        );
        let plain: Vec<_> = frame.rows.iter().map(Row::plain).collect();
        assert!(plain[plain.len() - 2].contains("回车 菜单"));
        assert!(plain.last().unwrap().contains("[OCR:就绪]"));
    }

    #[test]
    fn select_panel_moves_wraps_and_backs_out() {
        let mut p = SelectPanel {
            message: "主菜单".into(),
            options: vec!["甲".into(), "乙".into(), "丙".into()],
            selected: 0,
        };
        p.key(key(KeyCode::Up));
        assert_eq!(p.selected, 2);
        assert!(matches!(p.key(key(KeyCode::Enter)), Answer::Done(2)));
        assert!(matches!(p.key(key(KeyCode::Esc)), Answer::Back));
        let frame = p.frame("[已登录]", 40);
        let plain: Vec<_> = frame.rows.iter().map(Row::plain).collect();
        assert!(plain[0].starts_with("? 主菜单"));
        assert!(plain[3].contains("› 丙"));
        assert!(plain.last().unwrap().contains("[已登录]") || plain.len() > 5);
    }

    #[test]
    fn multi_panel_toggles_and_returns_checked() {
        let mut p = MultiPanel::new("选择讲座", &["a".into(), "b".into(), "c".into()], &[2]);
        p.key(key(KeyCode::Char(' ')));
        let Answer::Done(v) = p.key(key(KeyCode::Enter)) else {
            panic!("expected done");
        };
        assert_eq!(v, [0, 2]);
        p.key(key(KeyCode::Char('a')));
        assert!(p.checked.iter().all(|c| *c));
        assert!(p.frame("", 50).rows[0].plain().contains("已选 3 项"));
    }

    #[test]
    fn confirm_panel_keys() {
        let mut p = ConfirmPanel {
            message: "包括线上讲座？".into(),
            yes: true,
        };
        assert!(matches!(
            p.key(key(KeyCode::Char('n'))),
            Answer::Done(false)
        ));
        p.key(key(KeyCode::Down));
        assert!(matches!(p.key(key(KeyCode::Enter)), Answer::Done(false)));
        assert!(matches!(p.key(ctrl('c')), Answer::Back));
    }

    #[test]
    fn text_panel_shows_example_masks_secrets_and_keeps_spaces() {
        let mut p = TextPanel::new("校区：", "", "九龙湖校区；四牌楼校区", false);
        let plain: Vec<_> = p.frame("", 60).rows.iter().map(Row::plain).collect();
        assert!(plain[0].starts_with("? 校区："));
        assert!(plain[2].contains("九龙湖校区"));
        assert!(plain.last().unwrap().contains("例：九龙湖校区"));
        for c in " 九龙湖 ".chars() {
            p.key(key(KeyCode::Char(c)));
        }
        let Answer::Done(v) = p.key(key(KeyCode::Enter)) else {
            panic!("expected done");
        };
        assert_eq!(v, " 九龙湖 ");
        let mut pw = TextPanel::new("密码：", "", "", true);
        for c in "abc".chars() {
            pw.key(key(KeyCode::Char(c)));
        }
        let frame = pw.frame("", 40);
        assert!(frame.rows[2].plain().contains("•••"));
        assert!(!frame.rows[2].plain().contains("abc"));
        assert_eq!(pw.echo(&"abc".into()), "密码： •••");
        assert_eq!(frame.cursor.0, 2);
    }

    #[test]
    fn truncate_respects_display_width() {
        assert_eq!(truncate("讲座讲座", 5), "讲座…");
        assert_eq!(truncate("abc", 5), "abc");
    }
}
