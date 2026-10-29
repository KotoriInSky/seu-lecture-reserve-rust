use crate::auth::SessionExpired;
use serde_json::json;

/// Process exit codes; see `docs/CLI_SPEC.md` §3.5.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Usage = 1,
    Cancelled = 2,
    Auth = 3,
    Network = 4,
    NoCandidates = 5,
    Uncertain = 6,
    Partial = 7,
}
impl ErrorKind {
    pub fn code(self) -> i32 {
        self as i32
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Cancelled => "cancelled",
            Self::Auth => "auth",
            Self::Network => "network",
            Self::NoCandidates => "no_candidates",
            Self::Uncertain => "uncertain",
            Self::Partial => "partial",
        }
    }
}

#[derive(Debug)]
pub struct CliError {
    pub kind: ErrorKind,
    pub message: String,
    pub hint: Option<String>,
}
impl CliError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            hint: None,
        }
    }
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
}
impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CliError {}

pub fn is_cancel(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.downcast_ref::<inquire::InquireError>().is_some_and(|e| {
            matches!(
                e,
                inquire::InquireError::OperationCanceled
                    | inquire::InquireError::OperationInterrupted
            )
        })
    })
}

pub fn is_network(error: &anyhow::Error) -> bool {
    error.chain().any(|e| e.is::<reqwest::Error>())
}

pub fn classify(error: &anyhow::Error) -> ErrorKind {
    // anyhow's downcast also sees values attached with `.context(...)`.
    if let Some(e) = error.downcast_ref::<CliError>() {
        e.kind
    } else if is_cancel(error) {
        ErrorKind::Cancelled
    } else if is_network(error) {
        ErrorKind::Network
    } else if error.chain().any(|e| e.is::<SessionExpired>()) {
        ErrorKind::Auth
    } else {
        ErrorKind::Usage
    }
}

/// Wrap a login failure: transport errors stay network, everything else is auth.
pub fn auth_failure(error: anyhow::Error) -> anyhow::Error {
    if is_network(&error) || classify(&error) != ErrorKind::Usage {
        return error;
    }
    // The cause is printed after this context, so keep the label short.
    error.context(CliError::new(ErrorKind::Auth, "登录失败"))
}

pub fn hint_for(error: &anyhow::Error, kind: ErrorKind) -> Option<String> {
    if let Some(hint) = error
        .downcast_ref::<CliError>()
        .and_then(|e| e.hint.clone())
    {
        return Some(hint);
    }
    match kind {
        ErrorKind::Network => {
            Some("检查网络与代理；校外需先连接学校 VPN，或尝试 --proxy/--no-proxy".into())
        }
        ErrorKind::Auth => Some(
            "运行 seu-lecture-reserve login 重新登录；若已登录仍被重定向到 vpn.seu.edu.cn，说明当前网络需经学校 VPN 访问办事大厅，请先连接 aTrust 客户端"
                .into(),
        ),
        _ => None,
    }
}

pub fn error_json(error: &anyhow::Error, kind: ErrorKind) -> serde_json::Value {
    json!({"error": {
        "kind": kind.name(),
        "code": kind.code(),
        "message": format!("{error:#}"),
        "hint": hint_for(error, kind),
    }})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_documented_exit_codes() {
        let usage = anyhow::anyhow!("bad value");
        assert_eq!(classify(&usage), ErrorKind::Usage);
        assert_eq!(classify(&usage).code(), 1);
        let expired = anyhow::Error::from(SessionExpired).context("读取讲座");
        assert_eq!(classify(&expired), ErrorKind::Auth);
        let cancel = anyhow::Error::from(inquire::InquireError::OperationCanceled);
        assert_eq!(classify(&cancel).code(), 2);
        let none = anyhow::Error::from(CliError::new(ErrorKind::NoCandidates, "无候选"));
        assert_eq!(classify(&none).code(), 5);
        let login = auth_failure(anyhow::anyhow!("统一认证未通过"));
        assert_eq!(classify(&login).code(), 3);
        let json = error_json(&login, ErrorKind::Auth);
        assert_eq!(json["error"]["kind"], "auth");
        assert!(json["error"]["hint"].as_str().unwrap().contains("login"));
    }
}
