//! The only path that writes to the school system. Both the menu and
//! `book` come through [`submit`], which wraps [`run_batch`].
use super::Ctx;
use super::exit::{CliError, ErrorKind};
use super::log;
use super::session::{Session, sms};
use super::signal::{self, Phase};
use crate::{
    auth::{SchoolClient, SessionExpired},
    batch::{Backend, BatchOptions, ItemReport, ItemStatus, SubmitOutcome, run_batch},
    config::Credentials,
    domain::Lecture,
    ocr::Recognizer,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct SubmitOptions {
    pub buffer_minutes: i64,
    pub captcha_retries: u8,
    /// Skip `appiontCheck.do` on the first attempt (`book --fast --yes`).
    pub fast: bool,
}

/// Rejections that a full-flow retry cannot change.
fn final_rejection(reason: &str) -> bool {
    ["已满", "结束", "已预约", "重复", "冲突"]
        .iter()
        .any(|t| reason.contains(t))
}

struct LiveBackend<'a> {
    ctx: &'a Ctx,
    client: &'a SchoolClient,
    credentials: &'a Credentials,
    ocr: &'a mut Recognizer,
    fast: bool,
    /// Lectures that already used their single fast-path fallback.
    fell_back: HashSet<String>,
}
impl LiveBackend<'_> {
    fn auth_or(
        &self,
        error: anyhow::Error,
        fallback: impl FnOnce(anyhow::Error) -> SubmitOutcome,
    ) -> SubmitOutcome {
        if self.is_auth_error(&error) {
            SubmitOutcome::AuthExpired
        } else {
            fallback(error)
        }
    }

    /// Captcha → OCR → `addReservation.do`.
    fn attempt(&mut self, lecture: &Lecture) -> SubmitOutcome {
        let image = match self.client.captcha() {
            Ok(image) => {
                log::verbose(format!("已获取验证码图片（{} 字节）", image.len()));
                image
            }
            Err(e) => return self.auth_or(e, |_| SubmitOutcome::Failed("验证码获取失败".into())),
        };
        let prediction = match self.ocr.recognize(&image) {
            Ok(s) => s,
            Err(e) => {
                log::verbose(format!("验证码识别失败：{e:#}"));
                if matches!(self.ocr, Recognizer::Vlm(_)) {
                    self.ctx
                        .info(format!("验证码识别失败（{e:#}），将在次数限制内刷新重试。"));
                } else {
                    self.ctx
                        .info("验证码未识别为四位数字，将在次数限制内刷新重试。");
                }
                std::thread::sleep(Duration::from_secs(1));
                return SubmitOutcome::CaptchaRejected;
            }
        };
        let outcome = self.client.reserve(&lecture.id, &prediction);
        log::verbose(format!("提交结果：{outcome:?}"));
        if matches!(outcome, SubmitOutcome::CaptchaRejected) {
            std::thread::sleep(Duration::from_secs(1));
        }
        outcome
    }
}
impl Backend for LiveBackend<'_> {
    fn bookings(&mut self) -> Result<Vec<Lecture>> {
        self.client.bookings()
    }
    fn reauthenticate(&mut self) -> Result<()> {
        self.ctx.info("会话已失效，正在重新认证。");
        self.client.clear_session()?;
        let ctx = self.ctx;
        self.client.login(self.credentials, || sms(ctx))
    }
    fn is_auth_error(&self, error: &anyhow::Error) -> bool {
        error.downcast_ref::<SessionExpired>().is_some()
    }
    fn should_stop(&self) -> bool {
        signal::stop_requested()
    }
    fn submit(&mut self, lecture: &Lecture) -> SubmitOutcome {
        self.ctx.info(format!("正在处理：{}", lecture.title));
        let fast = self.fast && !self.fell_back.contains(&lecture.id);
        if fast {
            log::verbose("快速模式：跳过预约检查");
        } else if let Err(e) = self.client.precheck(&lecture.id) {
            log::verbose(format!("预约检查未通过：{e:#}"));
            return self.auth_or(e, |e| SubmitOutcome::Failed(e.to_string()));
        } else {
            log::verbose("预约检查通过");
        }
        let outcome = self.attempt(lecture);
        if fast
            && let SubmitOutcome::Failed(reason) = &outcome
            && !final_rejection(reason)
        {
            // A definite server rejection wrote nothing, so one full-flow retry is safe.
            self.ctx
                .info(format!("快速提交被拒绝（{reason}），回退完整流程一次。"));
            self.fell_back.insert(lecture.id.clone());
            return self.submit(lecture);
        }
        outcome
    }
}

/// Submit sequentially and verify against the booking records. Results that
/// stay uncertain get one more read-only booking query after a short delay.
pub fn submit(
    ctx: &Ctx,
    session: &mut Session,
    ocr: &mut Recognizer,
    selected: &[Lecture],
    options: SubmitOptions,
) -> Result<Vec<ItemReport>> {
    let credentials = session.credentials(ctx)?.clone();
    let mut reports = {
        let _phase = signal::enter(Phase::Writing);
        let mut backend = LiveBackend {
            ctx,
            client: &session.client,
            credentials: &credentials,
            ocr,
            fast: options.fast,
            fell_back: HashSet::new(),
        };
        run_batch(
            &mut backend,
            selected,
            BatchOptions {
                buffer_minutes: options.buffer_minutes,
                captcha_retries: options.captcha_retries.into(),
            },
        )?
    };
    if reports.iter().any(|r| r.status == ItemStatus::Uncertain) {
        ctx.info("存在待核实结果，4 秒后再查询一次预约记录……");
        std::thread::sleep(Duration::from_secs(4));
        match session.read(ctx, |c| c.bookings()) {
            Ok(bookings) => {
                for r in reports
                    .iter_mut()
                    .filter(|r| r.status == ItemStatus::Uncertain)
                {
                    if bookings.iter().any(|b| b.id == r.id) {
                        r.status = ItemStatus::Success;
                        r.reason = "verified in bookings on delayed recheck".into();
                    }
                }
            }
            Err(e) => ctx.info(format!("复查预约记录失败：{e:#}")),
        }
    }
    session.client.save_session()?;
    Ok(reports)
}

pub fn status_label(status: ItemStatus) -> &'static str {
    match status {
        ItemStatus::Success => "成功",
        ItemStatus::Failed => "失败",
        ItemStatus::Skipped => "跳过",
        ItemStatus::Uncertain => "结果待核实",
    }
}

fn count(reports: &[ItemReport], status: ItemStatus) -> usize {
    reports.iter().filter(|r| r.status == status).count()
}

pub fn summary_line(reports: &[ItemReport]) -> String {
    format!(
        "完成：{} 成功 / {} 失败 / {} 跳过 / {} 待核实",
        count(reports, ItemStatus::Success),
        count(reports, ItemStatus::Failed),
        count(reports, ItemStatus::Skipped),
        count(reports, ItemStatus::Uncertain),
    )
}

pub fn print_reports(reports: &[ItemReport], lectures: &[Lecture]) {
    println!("\n本次预约结果：");
    for report in reports {
        let title = lectures
            .iter()
            .find(|l| l.id == report.id)
            .map(|l| l.title.as_str())
            .unwrap_or(&report.id);
        println!(
            "[{}] {title} — {}",
            status_label(report.status),
            report.reason
        );
    }
    println!("{}", summary_line(reports));
}

pub fn reports_json(reports: &[ItemReport], lectures: &[Lecture]) -> Value {
    let results: Vec<_> = reports
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "title": lectures.iter().find(|l| l.id == r.id).map(|l| l.title.as_str()),
                "status": r.status,
                "status_text": status_label(r.status),
                "reason": r.reason,
            })
        })
        .collect();
    json!({
        "results": results,
        "summary": {
            "success": count(reports, ItemStatus::Success),
            "failed": count(reports, ItemStatus::Failed),
            "skipped": count(reports, ItemStatus::Skipped),
            "uncertain": count(reports, ItemStatus::Uncertain),
        }
    })
}

/// Exit status for a finished batch (`docs/CLI_SPEC.md` §3.5).
pub fn outcome(reports: &[ItemReport]) -> Result<()> {
    if count(reports, ItemStatus::Uncertain) > 0 {
        return Err(
            CliError::new(ErrorKind::Uncertain, "存在结果待核实的场次，未自动重试")
                .hint("登录学校系统核对预约记录后再决定是否重试")
                .into(),
        );
    }
    if count(reports, ItemStatus::Failed) > 0 {
        return Err(CliError::new(ErrorKind::Partial, "部分场次预约失败；成功场次已核验").into());
    }
    if reports
        .iter()
        .any(|r| r.reason == "stopped by user before submission")
    {
        return Err(CliError::new(ErrorKind::Cancelled, "已按 Ctrl+C 停止剩余场次").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: &str, status: ItemStatus, reason: &str) -> ItemReport {
        ItemReport {
            id: id.into(),
            status,
            reason: reason.into(),
        }
    }

    #[test]
    fn exit_codes_prioritise_uncertain_then_failure() {
        use super::super::exit::classify;
        let ok = [report("a", ItemStatus::Success, "verified in bookings")];
        assert!(outcome(&ok).is_ok());
        let partial = [
            report("a", ItemStatus::Success, "verified in bookings"),
            report("b", ItemStatus::Failed, "名额已满"),
        ];
        assert_eq!(classify(&outcome(&partial).unwrap_err()).code(), 7);
        let uncertain = [
            report("a", ItemStatus::Uncertain, "x"),
            report("b", ItemStatus::Failed, "y"),
        ];
        assert_eq!(classify(&outcome(&uncertain).unwrap_err()).code(), 6);
        let stopped = [
            report("a", ItemStatus::Success, "verified in bookings"),
            report(
                "b",
                ItemStatus::Skipped,
                "stopped by user before submission",
            ),
        ];
        assert_eq!(classify(&outcome(&stopped).unwrap_err()).code(), 2);
        let json = reports_json(&partial, &[]);
        assert_eq!(json["summary"]["success"], 1);
        assert_eq!(json["results"][1]["status"], "failed");
    }

    #[test]
    fn only_non_final_rejections_fall_back() {
        assert!(final_rejection("名额已满"));
        assert!(final_rejection("预约已结束"));
        assert!(final_rejection("您已预约该活动"));
        assert!(!final_rejection("请先完成预约检查"));
    }
}
