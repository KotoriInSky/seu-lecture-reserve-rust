//! Prompt abstraction: `Esc`/`Ctrl+C` become [`Step::Back`] instead of an error,
//! so navigation can be tested without a terminal.
use anyhow::Result;
use inquire::{Confirm, InquireError, MultiSelect, Select, Text};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<T> {
    Next(T),
    Back,
}

/// Unwrap a [`Step`], returning `Ok(Step::Back)` from the enclosing function.
macro_rules! next {
    ($e:expr) => {
        match $e? {
            $crate::cli::prompt::Step::Next(v) => v,
            $crate::cli::prompt::Step::Back => return Ok($crate::cli::prompt::Step::Back),
        }
    };
}
pub(crate) use next;

pub trait Prompt {
    fn select(&mut self, message: &str, options: &[String]) -> Result<Step<usize>>;
    fn multi_select(
        &mut self,
        message: &str,
        options: &[String],
        defaults: &[usize],
    ) -> Result<Step<Vec<usize>>>;
    fn text(&mut self, message: &str, initial: &str) -> Result<Step<String>>;
    fn confirm(&mut self, message: &str, default: bool) -> Result<Step<bool>>;
}

fn step<T>(result: Result<T, InquireError>) -> Result<Step<T>> {
    match result {
        Ok(v) => Ok(Step::Next(v)),
        Err(InquireError::OperationCanceled | InquireError::OperationInterrupted) => Ok(Step::Back),
        Err(e) => Err(e.into()),
    }
}

const HELP: &str = "Esc 返回上一级";

pub struct Terminal;
impl Prompt for Terminal {
    fn select(&mut self, message: &str, options: &[String]) -> Result<Step<usize>> {
        step(
            Select::new(message, options.to_vec())
                .with_help_message(&format!("↑↓ 移动 · Enter 确认 · {HELP}"))
                .raw_prompt()
                .map(|o| o.index),
        )
    }
    fn multi_select(
        &mut self,
        message: &str,
        options: &[String],
        defaults: &[usize],
    ) -> Result<Step<Vec<usize>>> {
        step(
            MultiSelect::new(message, options.to_vec())
                .with_default(defaults)
                .with_help_message(&format!("空格勾选 · Enter 继续 · {HELP}"))
                .raw_prompt()
                .map(|chosen| chosen.into_iter().map(|o| o.index).collect()),
        )
    }
    fn text(&mut self, message: &str, initial: &str) -> Result<Step<String>> {
        step(
            Text::new(message)
                .with_initial_value(initial)
                .with_help_message(HELP)
                .prompt(),
        )
    }
    fn confirm(&mut self, message: &str, default: bool) -> Result<Step<bool>> {
        step(
            Confirm::new(message)
                .with_default(default)
                .with_help_message(HELP)
                .prompt(),
        )
    }
}

/// Scripted answers for tests; panics when the script runs out.
#[cfg(test)]
#[derive(Debug, Clone)]
pub enum Answer {
    Select(usize),
    Multi(Vec<usize>),
    Text(&'static str),
    Confirm(bool),
    Back,
}
#[cfg(test)]
#[derive(Default)]
pub struct Scripted {
    pub answers: std::collections::VecDeque<Answer>,
    pub asked: Vec<String>,
}
#[cfg(test)]
impl Scripted {
    pub fn new(answers: impl IntoIterator<Item = Answer>) -> Self {
        Self {
            answers: answers.into_iter().collect(),
            asked: vec![],
        }
    }
    fn answer(&mut self, message: &str) -> Answer {
        self.asked.push(message.to_owned());
        self.answers
            .pop_front()
            .unwrap_or_else(|| panic!("no scripted answer for {message}"))
    }
}
#[cfg(test)]
impl Prompt for Scripted {
    fn select(&mut self, message: &str, options: &[String]) -> Result<Step<usize>> {
        Ok(match self.answer(message) {
            Answer::Select(i) => {
                assert!(i < options.len());
                Step::Next(i)
            }
            Answer::Back => Step::Back,
            other => panic!("{message}: expected select, got {other:?}"),
        })
    }
    fn multi_select(
        &mut self,
        message: &str,
        _: &[String],
        _: &[usize],
    ) -> Result<Step<Vec<usize>>> {
        Ok(match self.answer(message) {
            Answer::Multi(v) => Step::Next(v),
            Answer::Back => Step::Back,
            other => panic!("{message}: expected multi-select, got {other:?}"),
        })
    }
    fn text(&mut self, message: &str, _: &str) -> Result<Step<String>> {
        Ok(match self.answer(message) {
            Answer::Text(s) => Step::Next(s.to_owned()),
            Answer::Back => Step::Back,
            other => panic!("{message}: expected text, got {other:?}"),
        })
    }
    fn confirm(&mut self, message: &str, _: bool) -> Result<Step<bool>> {
        Ok(match self.answer(message) {
            Answer::Confirm(b) => Step::Next(b),
            Answer::Back => Step::Back,
            other => panic!("{message}: expected confirm, got {other:?}"),
        })
    }
}
