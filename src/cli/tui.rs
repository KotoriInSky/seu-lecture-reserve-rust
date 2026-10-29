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
    Border(String),
    /// `prefix` is the box edge and prompt, `text` the visible input.
    Input {
        prefix: String,
        text: String,
        suffix: String,
    },
    Popup {
        text: String,
        selected: bool,
    },
    Footer(String),
}
impl Row {
    pub fn text(&self) -> String {
        self.plain()
    }
    pub fn plain(&self) -> String {
        match self {
            Row::Border(s) | Row::Footer(s) => s.clone(),
            Row::Input {
                prefix,
                text,
                suffix,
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

/// Screen lines taken by rows drawn earlier, at the terminal's current
/// width: a row wider than the terminal (e.g. after a resize) wraps.
pub fn screen_lines(widths: &[usize], cols: usize) -> u16 {
    let cols = cols.max(1);
    widths
        .iter()
        .map(|w| w.max(&1).div_ceil(cols))
        .sum::<usize>() as u16
}

pub struct Editor {
    pub state: State,
    pub color: bool,
    /// Display widths of the drawn rows above the cursor row.
    above: Vec<usize>,
}
impl Editor {
    pub fn new(history: Vec<String>, color: bool) -> Self {
        Self {
            state: State {
                history,
                ..State::default()
            },
            color,
            above: Vec::new(),
        }
    }

    fn erase(&mut self, out: &mut impl Write) -> io::Result<()> {
        let cols = terminal::size().map(|(c, _)| c as usize).unwrap_or(80);
        let up = screen_lines(&self.above, cols);
        if up > 0 {
            queue!(out, cursor::MoveUp(up))?;
        }
        queue!(
            out,
            cursor::MoveToColumn(0),
            Clear(ClearType::FromCursorDown)
        )?;
        self.above.clear();
        Ok(())
    }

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

    fn paint(&self, out: &mut impl Write, row: &Row) -> io::Result<()> {
        let dim = |out: &mut _, s: &str| self.dim(out, s);
        match row {
            Row::Border(s) | Row::Footer(s) => dim(out, s),
            Row::Input {
                prefix,
                text,
                suffix,
            } => {
                let (edge, mark) = prefix.split_at(prefix.len() - PROMPT_MARK.len());
                dim(out, edge)?;
                if self.color {
                    queue!(
                        out,
                        SetForegroundColor(Color::Cyan),
                        Print(mark),
                        ResetColor
                    )?;
                } else {
                    queue!(out, Print(mark))?;
                }
                queue!(out, Print(text))?;
                dim(out, suffix)
            }
            Row::Popup { text, selected } => {
                if *selected && self.color {
                    queue!(
                        out,
                        SetForegroundColor(Color::Cyan),
                        SetAttribute(Attribute::Bold),
                        Print(text),
                        SetAttribute(Attribute::Reset),
                        ResetColor
                    )
                } else if *selected {
                    queue!(out, Print(text))
                } else {
                    dim(out, text)
                }
            }
        }
    }

    fn draw(&mut self, assist: &dyn Assist, status: &str) -> io::Result<()> {
        let cols = terminal::size().map(|(c, _)| c as usize).unwrap_or(80);
        let frame = layout(&self.state, assist, status, cols);
        let mut out = io::stdout().lock();
        self.erase(&mut out)?;
        for (i, row) in frame.rows.iter().enumerate() {
            if i > 0 {
                queue!(out, Print("\r\n"))?;
            }
            self.paint(&mut out, row)?;
        }
        let up = (frame.rows.len() - 1 - frame.cursor.0) as u16;
        if up > 0 {
            queue!(out, cursor::MoveUp(up))?;
        }
        queue!(out, cursor::MoveToColumn(frame.cursor.1 as u16))?;
        self.above = frame.rows[..frame.cursor.0]
            .iter()
            .map(|r| width(&r.text()))
            .collect();
        out.flush()
    }

    /// Replace the block with a one-line echo of what was entered.
    fn finish(&mut self, echo: Option<&str>) -> io::Result<()> {
        let mut out = io::stdout().lock();
        self.erase(&mut out)?;
        if let Some(line) = echo {
            if self.color {
                queue!(
                    out,
                    SetForegroundColor(Color::Cyan),
                    Print(PROMPT_MARK),
                    ResetColor
                )?;
            } else {
                queue!(out, Print(PROMPT_MARK))?;
            }
            queue!(out, Print(line), Print("\r\n"))?;
        }
        out.flush()
    }

    pub fn read_line(&mut self, assist: &dyn Assist, status: &str) -> io::Result<ReadResult> {
        self.state.reset();
        let _raw = RawGuard::enter()?;
        self.above.clear();
        self.draw(assist, status)?;
        loop {
            let action = match event::read()? {
                Event::Key(key) => self.state.handle(key, assist),
                Event::Paste(text) => {
                    self.state.insert(&text.replace(['\r', '\n'], " "));
                    Action::Continue
                }
                Event::Resize(..) => Action::Continue,
                _ => continue,
            };
            match action {
                Action::Continue => self.draw(assist, status)?,
                Action::ClearScreen => {
                    crossterm::execute!(io::stdout(), Clear(ClearType::All), cursor::MoveTo(0, 0))?;
                    self.above.clear();
                    self.draw(assist, status)?;
                }
                Action::Submit(line) => {
                    self.finish(Some(&line))?;
                    return Ok(ReadResult::Line(line));
                }
                Action::Interrupt => {
                    self.finish(None)?;
                    return Ok(ReadResult::Interrupted);
                }
                Action::Eof => {
                    self.finish(None)?;
                    return Ok(ReadResult::Eof);
                }
            }
        }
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
    fn wrapped_rows_count_as_several_screen_lines() {
        assert_eq!(screen_lines(&[131], 59), 3);
        assert_eq!(screen_lines(&[58, 0], 59), 2);
        assert_eq!(screen_lines(&[], 59), 0);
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
    fn truncate_respects_display_width() {
        assert_eq!(truncate("讲座讲座", 5), "讲座…");
        assert_eq!(truncate("abc", 5), "abc");
    }
}
