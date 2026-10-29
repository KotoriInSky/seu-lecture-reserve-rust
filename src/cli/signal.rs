//! Ctrl+C handling by phase. Outside waiting/submission it exits (code 2).
//! While waiting it requests a stop; while submitting it requests a stop that
//! takes effect only after the current lecture has been verified.
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

const NORMAL: u8 = 0;
const WAITING: u8 = 1;
const WRITING: u8 = 2;

static PHASE: AtomicU8 = AtomicU8::new(NORMAL);
static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Waiting,
    Writing,
}

pub fn install() {
    // A second install attempt (e.g. in tests) is harmless; keep the first.
    let _ = ctrlc::set_handler(|| match PHASE.load(Ordering::SeqCst) {
        WAITING => {
            STOP.store(true, Ordering::SeqCst);
            eprintln!("\n收到 Ctrl+C，停止等待。");
        }
        WRITING => {
            if !STOP.swap(true, Ordering::SeqCst) {
                eprintln!("\n收到 Ctrl+C：当前场次提交并核验后停止，剩余场次不再提交。");
            } else {
                eprintln!("\n仍在核验当前场次，请稍候；强行关闭可能留下待核实状态。");
            }
        }
        _ => {
            // Never leave the terminal confined to a scroll region.
            super::tui::restore_terminal();
            eprintln!("\n已取消。");
            std::process::exit(2);
        }
    });
}

/// Enter a phase until the guard is dropped; clears any earlier stop request.
pub struct Guard(u8);
pub fn enter(phase: Phase) -> Guard {
    STOP.store(false, Ordering::SeqCst);
    let code = match phase {
        Phase::Waiting => WAITING,
        Phase::Writing => WRITING,
    };
    Guard(PHASE.swap(code, Ordering::SeqCst))
}
impl Drop for Guard {
    fn drop(&mut self) {
        PHASE.store(self.0, Ordering::SeqCst);
        STOP.store(false, Ordering::SeqCst);
    }
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// Sleep in short slices; returns `false` if a stop was requested.
pub fn sleep(duration: Duration) -> bool {
    let end = Instant::now() + duration;
    loop {
        if stop_requested() {
            return false;
        }
        let now = Instant::now();
        if now >= end {
            return true;
        }
        std::thread::sleep((end - now).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
pub fn request_stop() {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_restores_phase_and_sleep_honours_stop() {
        {
            let _g = enter(Phase::Writing);
            assert_eq!(PHASE.load(Ordering::SeqCst), WRITING);
            {
                let _w = enter(Phase::Waiting);
                assert_eq!(PHASE.load(Ordering::SeqCst), WAITING);
                request_stop();
                assert!(!sleep(Duration::from_secs(5)));
            }
            assert_eq!(PHASE.load(Ordering::SeqCst), WRITING);
            assert!(!stop_requested());
            assert!(sleep(Duration::from_millis(10)));
        }
        assert_eq!(PHASE.load(Ordering::SeqCst), NORMAL);
    }
}
