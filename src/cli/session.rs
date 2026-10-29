use super::Ctx;
use super::exit::{CliError, ErrorKind, auth_failure};
use crate::{
    auth::{SchoolClient, SessionExpired},
    config::Credentials,
    storage,
};
use anyhow::{Context, Result, ensure};
use inquire::{Password, Text};

pub fn sms(ctx: &Ctx) -> Result<String> {
    ctx.require_input("短信二次认证")?;
    Ok(Password::new("学校已发送短信验证码，请输入：")
        .without_confirmation()
        .prompt()?)
}

/// Saved DPAPI credentials, or a terminal prompt (saved again on Windows).
pub fn credentials(ctx: &Ctx, replace: bool) -> Result<Credentials> {
    let path = ctx.store.credentials_path();
    if storage::persistence_available() && !replace {
        match storage::load_secret(&path) {
            Ok(Some(c)) => return Ok(c),
            Ok(None) => {}
            Err(_) => eprintln!("原凭据无法解密，请重新输入。"),
        }
    }
    if !ctx.interactive() {
        return Err(CliError::new(ErrorKind::Auth, "没有可用的已保存凭据")
            .hint("在终端运行 seu-lecture-reserve login，或使用 login --credentials-stdin")
            .into());
    }
    let card_number = Text::new("一卡通号：").prompt()?.trim().to_owned();
    let password = Password::new("统一认证密码：")
        .without_confirmation()
        .prompt()?;
    ensure!(
        !card_number.is_empty() && !password.is_empty(),
        "账号和密码不能为空"
    );
    let c = Credentials {
        card_number,
        password,
    };
    if storage::persistence_available() {
        storage::save_secret(&path, &c)?;
    }
    Ok(c)
}

pub fn read_stdin_credentials() -> Result<Credentials> {
    let c: Credentials = serde_json::from_reader(std::io::stdin().lock())
        .context("标准输入应为包含 card_number 和 password 的 JSON")?;
    ensure!(
        !c.card_number.trim().is_empty() && !c.password.is_empty(),
        "账号和密码不能为空"
    );
    Ok(c)
}

/// Client backed by the saved session; an unreadable session is set aside.
pub fn open_client(ctx: &Ctx, proxy: bool) -> Result<SchoolClient> {
    let session = ctx.store.session_path();
    match SchoolClient::new(session.clone(), proxy) {
        Ok(client) => Ok(client),
        Err(e) if session.exists() => {
            eprintln!("保存的会话不可用，将重新登录：{e}");
            std::fs::rename(&session, session.with_extension("invalid.dpapi"))?;
            SchoolClient::new(session, proxy)
        }
        Err(e) => Err(e),
    }
}

/// A logged-in client that re-authenticates at most once per run.
pub struct Session<'a> {
    pub ctx: &'a Ctx,
    pub client: SchoolClient,
    credentials: Option<Credentials>,
    renewed: bool,
}
impl<'a> Session<'a> {
    pub fn new(ctx: &'a Ctx, client: SchoolClient, credentials: Option<Credentials>) -> Self {
        Self {
            ctx,
            client,
            credentials,
            renewed: false,
        }
    }
    /// Credentials are only requested when the saved session is not enough.
    pub fn credentials(&mut self) -> Result<&Credentials> {
        if self.credentials.is_none() {
            self.credentials = Some(credentials(self.ctx, false)?);
        }
        Ok(self.credentials.as_ref().unwrap())
    }
    pub fn renewed(&self) -> bool {
        self.renewed
    }
    pub fn login(&mut self) -> Result<()> {
        let ctx = self.ctx;
        let credentials = self.credentials()?.clone();
        self.client.clear_session()?;
        self.client
            .login(&credentials, || sms(ctx))
            .map_err(auth_failure)
    }
    pub fn read<T>(&mut self, read: impl Fn(&SchoolClient) -> Result<T>) -> Result<T> {
        match read(&self.client) {
            Err(error) if !self.renewed && error.downcast_ref::<SessionExpired>().is_some() => {
                self.renewed = true;
                self.login()?;
                read(&self.client)
            }
            result => result,
        }
    }
}
