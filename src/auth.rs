use crate::{config::Credentials, storage};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::blocking::{Client, Response};
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use rsa::{Pkcs1v15Encrypt, RsaPublicKey, pkcs8::DecodePublicKey};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};

pub const ENTRY: &str = "https://ehall.seu.edu.cn/gsapp/sys/yddjzxxtjappseu/*default/index.do";
const AUTH: &str = "https://auth.seu.edu.cn/auth/casback/";
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

#[derive(Debug)]
pub struct SessionExpired;
impl std::fmt::Display for SessionExpired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "登录会话已失效，请重新认证")
    }
}
impl std::error::Error for SessionExpired {}

const VPN_HOST: &str = "vpn.seu.edu.cn";
/// The VPN (Sangfor aTrust) "校内人员" login: it redirects to the same unified
/// authentication with a VPN `service`. Verified 2026-10-29.
const VPN_CAS_LOGIN: &str = "https://vpn.seu.edu.cn/passport/v1/public/casLogin?sfDomain=CAS-auth";
/// Every aTrust portal API call from a plain browser carries these; without
/// them the server answers 400. Verified 2026-11-11.
const VPN_API_QUERY: &str = "clientType=SDPBrowserClient&platform=Windows&lang=zh-CN";
/// The unified authentication's 30-day trusted-device cookie: keeping it
/// across re-logins spares an SMS each time.
const TRUSTED_DEVICE_COOKIE: &str = "TRUST_DEVICE_";

/// A copy of `store` holding only the trusted-device cookies.
fn trusted_device_only(store: &CookieStore) -> Result<CookieStore> {
    let mut plain = Vec::new();
    cookie_store::serde::json::save_incl_expired_and_nonpersistent(store, &mut plain)
        .map_err(|_| anyhow::anyhow!("会话序列化失败"))?;
    let cookies: Vec<Value> = serde_json::from_slice(&plain)?;
    let kept: Vec<Value> = cookies
        .into_iter()
        .filter(|c| {
            c["raw_cookie"]
                .as_str()
                .is_some_and(|raw| raw.starts_with(TRUSTED_DEVICE_COOKIE))
        })
        .collect();
    cookie_store::serde::json::load(serde_json::to_vec(&kept)?.as_slice())
        .map_err(|_| anyhow::anyhow!("会话格式无效"))
}

fn school_url(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && matches!(url.host_str(), Some("ehall.seu.edu.cn" | "auth.seu.edu.cn"))
}

/// Hosts a login redirect chain may pass through: the business site, the
/// unified authentication, and the school VPN gateway that fronts it.
fn login_chain_url(url: &url::Url) -> bool {
    school_url(url)
        || (matches!(url.scheme(), "http" | "https") && url.host_str() == Some(VPN_HOST))
}

fn redirect_target(response: &Response) -> Option<url::Url> {
    response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|l| response.url().join(l).ok())
}

pub fn service_from_login_url(url: &url::Url) -> Result<String> {
    ensure!(
        url.host_str() == Some("auth.seu.edu.cn"),
        "未进入学校统一认证页，可能被代理或网络门户重定向"
    );
    let query = url
        .fragment()
        .and_then(|s| s.split_once('?').map(|(_, q)| q))
        .or(url.query())
        .context("认证页缺少 service 参数")?;
    let service = url::form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == "service")
        .map(|(_, v)| v.into_owned())
        .context("认证页缺少 service 参数")?;
    let target = url::Url::parse(&service)?;
    ensure!(
        login_chain_url(&target) && target.host_str() != Some("auth.seu.edu.cn"),
        "认证 service 不属于学校办事大厅或学校 VPN"
    );
    Ok(service)
}

pub fn encrypt_field(key: &str, text: &str) -> Result<String> {
    let normalized = key.replace('-', "+").replace('_', "/");
    let public = RsaPublicKey::from_public_key_der(
        &STANDARD.decode(normalized).context("认证公钥编码不正确")?,
    )
    .context("认证公钥格式不正确")?;
    Ok(STANDARD.encode(
        public
            .encrypt(&mut rand::thread_rng(), Pkcs1v15Encrypt, text.as_bytes())
            .context("无法加密认证字段")?,
    ))
}

pub fn checked_response(response: Response) -> Result<Response> {
    let status = response.status();
    if response.url().host_str() == Some("auth.seu.edu.cn") || status.as_u16() == 401 {
        return Err(SessionExpired.into());
    }
    ensure!(
        response.url().host_str() == Some("ehall.seu.edu.cn"),
        "登录会话已失效或请求进入网络门户，请重新认证"
    );
    if status.is_redirection() {
        let target = redirect_target(&response);
        // Being sent to the school VPN gateway means the session is gone.
        if target.as_ref().and_then(|u| u.host_str()) == Some(VPN_HOST) {
            return Err(SessionExpired.into());
        }
        // Only the host is reported: query strings may carry tickets.
        let target = target
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| "未知地址".into());
        bail!(
            "学校接口返回 HTTP {}（重定向到 {target}），通常是网络门户、VPN 或代理拦截",
            status.as_u16()
        );
    }
    ensure!(status.is_success(), "学校接口返回 HTTP {}", status.as_u16());
    Ok(response)
}

/// Where the business entry sends an anonymous visitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryProbe {
    /// Redirect to the unified authentication page: the normal state.
    Auth,
    /// The entry page itself loaded (cookies already valid).
    Open,
    /// Redirected somewhere else, e.g. a VPN or captive portal.
    Portal(String),
    Unexpected(u16),
}

pub fn classify_entry(status: u16, location: Option<&url::Url>) -> EntryProbe {
    match (status, location) {
        (200..=299, _) => EntryProbe::Open,
        // The VPN gateway leads to the same unified authentication.
        (300..=399, Some(url)) if matches!(url.host_str(), Some("auth.seu.edu.cn" | VPN_HOST)) => {
            EntryProbe::Auth
        }
        (300..=399, Some(url)) => {
            EntryProbe::Portal(url.host_str().unwrap_or("未知地址").to_owned())
        }
        (code, _) => EntryProbe::Unexpected(code),
    }
}

/// One read-only request to the entry page, without cookies or redirects.
pub fn probe_entry(use_system_proxy: bool) -> Result<EntryProbe> {
    let mut builder = Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none());
    if !use_system_proxy {
        builder = builder.no_proxy();
    }
    let response = send(builder.build()?.get(ENTRY))?;
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|l| response.url().join(l).ok());
    Ok(classify_entry(
        response.status().as_u16(),
        location.as_ref(),
    ))
}

pub fn send(request: reqwest::blocking::RequestBuilder) -> Result<Response> {
    request
        .send()
        .map_err(|e| anyhow::anyhow!(e.without_url()))
        .context("请求学校服务器失败")
}

pub struct SchoolClient {
    pub http: Client,
    login_http: Client,
    jar: Arc<CookieStoreMutex>,
    session_path: Option<PathBuf>,
}

impl SchoolClient {
    /// Drop the login session before signing in again; the trusted-device
    /// cookie stays so the school does not ask for another SMS.
    pub fn clear_session(&self) -> Result<()> {
        let mut store = self
            .jar
            .lock()
            .map_err(|_| anyhow::anyhow!("会话锁不可用"))?;
        *store = trusted_device_only(&store)?;
        Ok(())
    }
    pub fn new(session_path: PathBuf, use_system_proxy: bool) -> Result<Self> {
        let session_path = storage::persistence_available().then_some(session_path);
        Self::with_session_path(session_path, use_system_proxy)
    }

    /// Keep cookies in memory only, including on Windows.
    pub fn new_ephemeral(use_system_proxy: bool) -> Result<Self> {
        Self::with_session_path(None, use_system_proxy)
    }

    fn with_session_path(session_path: Option<PathBuf>, use_system_proxy: bool) -> Result<Self> {
        let bytes = session_path.as_ref().map(std::fs::read).transpose();
        let store = match bytes {
            Ok(Some(bytes)) => {
                let plain = storage::open(&bytes)?;
                cookie_store::serde::json::load(plain.as_slice())
                    .map_err(|_| anyhow::anyhow!("保存的会话格式无效，请重新登录"))?
            }
            Ok(None) => CookieStore::default(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => CookieStore::default(),
            Err(e) => return Err(e).context("读取会话失败"),
        };
        let jar = Arc::new(CookieStoreMutex::new(store));
        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .cookie_provider(jar.clone())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("重定向次数过多")
                } else if school_url(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }));
        if !use_system_proxy {
            builder = builder.no_proxy();
        }
        let mut login_builder = Client::builder()
            .user_agent(USER_AGENT)
            .cookie_provider(jar.clone())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25))
            .redirect(reqwest::redirect::Policy::none());
        if !use_system_proxy {
            login_builder = login_builder.no_proxy();
        }
        Ok(Self {
            http: builder.build()?,
            login_http: login_builder.build()?,
            jar,
            session_path,
        })
    }

    pub fn save_session(&self) -> Result<()> {
        let Some(session_path) = &self.session_path else {
            return Ok(());
        };
        let guard = self
            .jar
            .lock()
            .map_err(|_| anyhow::anyhow!("会话锁不可用"))?;
        let mut plain = Vec::new();
        cookie_store::serde::json::save_incl_expired_and_nonpersistent(&guard, &mut plain)
            .map_err(|_| anyhow::anyhow!("会话序列化失败"))?;
        if let Some(parent) = session_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(session_path, storage::seal(&plain)?)?;
        Ok(())
    }

    fn auth_json(&self, endpoint: &str, body: &Value) -> Result<Value> {
        let response = send(self.http.post(format!("{AUTH}{endpoint}")).json(body))?;
        ensure!(
            response.status().is_success() && response.url().host_str() == Some("auth.seu.edu.cn"),
            "统一认证接口不可用"
        );
        response
            .json()
            .map_err(|e| anyhow::anyhow!(e.without_url()))
            .context("统一认证返回了无法识别的数据")
    }

    /// Where the business entry sends this session: already signed in, the
    /// unified authentication for ehall, or the aTrust gateway's `verify` URL.
    fn login_entry(&self) -> Result<Entry> {
        let mut url = url::Url::parse(ENTRY)?;
        for _ in 0..10 {
            let response = send(self.login_http.get(url.clone()))?;
            if response.status().is_success() {
                ensure!(
                    url.host_str() == Some("ehall.seu.edu.cn"),
                    "学校登录入口停在 {}，未进入统一认证页",
                    url.host_str().unwrap_or("未知地址")
                );
                return Ok(Entry::SignedIn);
            }
            let next = redirect_target(&response).context("学校登录入口没有返回认证重定向")?;
            if next.host_str() == Some(VPN_HOST) {
                return Ok(Entry::Vpn(next));
            }
            if next.host_str() == Some("auth.seu.edu.cn") {
                return service_from_login_url(&next).map(Entry::Auth);
            }
            ensure!(
                school_url(&next),
                "学校登录入口被重定向到 {}，可能是网络门户或代理拦截",
                next.host_str().unwrap_or("未知地址")
            );
            url = next;
        }
        bail!("学校登录入口重定向次数过多")
    }

    /// Follow a post-login redirect chain so every hop (VPN gateway included)
    /// can set its cookies; returns the page it finally lands on.
    fn follow_login_chain(&self, start: url::Url) -> Result<url::Url> {
        let mut url = start;
        for _ in 0..10 {
            let response = send(self.login_http.get(url.clone()))?;
            let status = response.status();
            if status.is_success() {
                return Ok(url);
            }
            ensure!(
                status.is_redirection(),
                "统一认证回跳返回 HTTP {}",
                status.as_u16()
            );
            let next = redirect_target(&response).context("统一认证回跳缺少地址")?;
            ensure!(
                login_chain_url(&next),
                "统一认证回跳到 {}，不属于学校",
                next.host_str().unwrap_or("未知地址")
            );
            url = next;
        }
        bail!("统一认证回跳次数过多")
    }

    /// One unified-authentication sign-in for `service` (ehall or the VPN
    /// portal), with the SMS second factor if asked; returns where it lands.
    fn cas_login(
        &self,
        service: &str,
        credentials: &Credentials,
        read_sms: &mut impl FnMut() -> Result<String>,
    ) -> Result<url::Url> {
        let mut sms = String::new();
        for attempt in 0..2 {
            let key = self.auth_json("getChiperKey", &json!({}))?;
            let key = key
                .get("publicKey")
                .and_then(Value::as_str)
                .context("认证服务未返回公钥")?;
            let response=self.auth_json("casLogin",&json!({
                "service":service,"username":credentials.card_number,"password":encrypt_field(key,&credentials.password)?,
                "captcha":"","rememberMe":false,"loginType":"account","wxBinded":false,
                "mobilePhoneNum":"","mobileVerifyCode":if sms.is_empty(){String::new()}else{encrypt_field(key,&sms)?},"fingerPrint":null
            }))?;
            match response.get("code").and_then(Value::as_i64) {
                Some(200) => {
                    let encoded = response
                        .get("redirectUrl")
                        .and_then(Value::as_str)
                        .context("认证成功但缺少回跳地址")?;
                    // The school already percent-encodes redirectUrl; encoding it again breaks CAS.
                    let decoded = url::form_urlencoded::parse(format!("u={encoded}").as_bytes())
                        .next()
                        .context("回跳地址为空")?
                        .1
                        .into_owned();
                    // The redirect returns to the `service`: ehall, or the VPN gateway.
                    ensure!(
                        login_chain_url(&url::Url::parse(&decoded)?),
                        "认证回跳地址不属于学校"
                    );
                    let landed = self.follow_login_chain(url::Url::parse(&format!(
                        "{AUTH}loginRedirect?redirectUrl={encoded}"
                    ))?)?;
                    ensure!(
                        landed.host_str() != Some("auth.seu.edu.cn"),
                        "统一认证回跳后仍停留在认证页，请稍后重试"
                    );
                    return Ok(landed);
                }
                Some(502) if attempt == 0 => {
                    let sent = self
                        .auth_json("sendStage2Code", &json!({"userId":credentials.card_number}))?;
                    ensure!(
                        sent.get("code").and_then(Value::as_i64) == Some(200),
                        "短信验证码发送失败，请稍后重试"
                    );
                    sms = read_sms()?;
                    ensure!(!sms.trim().is_empty(), "短信验证码为空，已停止登录");
                    sms = sms.trim().to_owned();
                }
                Some(4000) => bail!("学校要求登录图形验证码；当前尚未验证该认证分支，请稍后再试"),
                code => bail!(
                    "统一认证未通过（状态 {:?}），请检查账号、密码或短信验证码",
                    code
                ),
            }
        }
        bail!("统一认证未完成")
    }

    /// Call the aTrust portal API the way its web page does.
    ///
    /// `path` may carry its own query; the CSRF header is only sent once the
    /// portal has handed out a token (an empty one is rejected with 403).
    fn vpn_api(&self, post: bool, path: &str, csrf: Option<&str>, body: &Value) -> Result<Value> {
        let joiner = if path.contains('?') { '&' } else { '?' };
        let url = format!("https://{VPN_HOST}{path}{joiner}{VPN_API_QUERY}");
        let mut request = if post {
            self.login_http.post(url).json(body)
        } else {
            self.login_http.get(url)
        };
        if let Some(csrf) = csrf.filter(|c| !c.is_empty()) {
            let trace = format!("{:016x}", rand::random::<u64>());
            request = request
                .header("x-csrf-token", csrf)
                .header("x-sdp-traceid", trace);
        }
        let response = send(request)?;
        let name = path.split('?').next().unwrap_or(path);
        ensure!(
            response.status().is_success(),
            "学校 VPN 接口 {name} 返回 HTTP {}",
            response.status().as_u16()
        );
        let value: Value = response
            .json()
            .map_err(|e| anyhow::anyhow!(e.without_url()))
            .context("学校 VPN 返回了无法识别的数据")?;
        ensure!(
            value["code"].as_i64() == Some(0),
            "学校 VPN 登录未完成（{name}）：{}",
            value["message"].as_str().unwrap_or("未知错误")
        );
        Ok(value)
    }

    /// Finish the aTrust web sign-in after the CAS callback: report a browser
    /// endpoint, then walk `nextService` until the portal session is complete.
    fn vpn_finish(&self, callback: &url::Url) -> Result<()> {
        let (mut next, ticket) = vpn_callback(callback)?;
        let config = self.vpn_api(
            false,
            "/passport/v1/public/authConfig?mod=1",
            None,
            &Value::Null,
        )?;
        let csrf = config["data"]["security"]["csrfToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if let Some(ticket) = ticket {
            let device = vpn_device_id();
            let body = json!({"ticket": ticket, "deviceId": device,
                "env": {"endpoint": {"device_id": device, "device": {"type": "browser"}}}});
            self.vpn_api(true, "/controller/v1/public/reportEnv", Some(&csrf), &body)?;
        }
        for _ in 0..4 {
            let result = match next.as_str() {
                "" => return Ok(()),
                "auth/authCheck" => self.vpn_api(
                    false,
                    "/passport/v1/auth/authCheck",
                    Some(&csrf),
                    &Value::Null,
                )?,
                "auth/accessCheck" => self.vpn_api(
                    true,
                    "/passport/v1/auth/accessCheck",
                    Some(&csrf),
                    &json!({}),
                )?,
                other => bail!("学校 VPN 要求额外的认证步骤（{other}），程序暂不支持"),
            };
            next = result["data"]["nextService"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
        }
        bail!("学校 VPN 登录步骤过多")
    }

    /// Sign in to the aTrust web portal, then revisit the gateway's `verify`
    /// URL so it lets this session through to ehall. Returns ehall's own CAS
    /// `service`, or `None` when ehall is already signed in.
    fn vpn_login(
        &self,
        credentials: &Credentials,
        read_sms: &mut impl FnMut() -> Result<String>,
        verify: url::Url,
    ) -> Result<Option<String>> {
        // Open the gateway's sign-in page first, as the browser does.
        self.follow_login_chain(verify.clone())?;
        let portal = self.follow_login_chain(url::Url::parse(VPN_CAS_LOGIN)?)?;
        let service = service_from_login_url(&portal)?;
        ensure!(
            url::Url::parse(&service)?.host_str() == Some(VPN_HOST),
            "学校 VPN 的统一认证入口异常"
        );
        let callback = self.cas_login(&service, credentials, read_sms)?;
        self.vpn_finish(&callback)?;
        let landed = self.follow_login_chain(verify)?;
        match landed.host_str() {
            Some("ehall.seu.edu.cn") => Ok(None),
            Some("auth.seu.edu.cn") => {
                let service = service_from_login_url(&landed)?;
                ensure!(
                    url::Url::parse(&service)?.host_str() == Some("ehall.seu.edu.cn"),
                    "学校 VPN 放行后的认证目标不是办事大厅"
                );
                Ok(Some(service))
            }
            _ => bail!("已登录学校 VPN，但网关仍未放行办事大厅"),
        }
    }

    pub fn login(
        &self,
        credentials: &Credentials,
        mut read_sms: impl FnMut() -> Result<String>,
    ) -> Result<()> {
        let service = match self.login_entry()? {
            Entry::SignedIn => None,
            Entry::Auth(service) => Some(service),
            Entry::Vpn(verify) => self.vpn_login(credentials, &mut read_sms, verify)?,
        };
        if let Some(service) = service {
            let landed = self.cas_login(&service, credentials, &mut read_sms)?;
            ensure!(
                landed.host_str() == Some("ehall.seu.edu.cn"),
                "统一认证回跳后没有回到办事大厅"
            );
        }
        // Authentication still needs verification through the business API by caller.
        self.save_session()?;
        Ok(())
    }
}

enum Entry {
    SignedIn,
    Auth(String),
    Vpn(url::Url),
}

/// `nextService` and, when the portal asks for an endpoint report first, the
/// report ticket from the aTrust CAS callback page.
fn vpn_callback(callback: &url::Url) -> Result<(String, Option<String>)> {
    ensure!(
        callback.host_str() == Some(VPN_HOST),
        "学校 VPN 统一认证回跳异常"
    );
    let param = |key: &str| {
        callback
            .query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let data: Value = param("data")
        .and_then(|d| serde_json::from_str(&d).ok())
        .unwrap_or(Value::Null);
    let ticket = (data["env"]["need"].as_bool() == Some(true))
        .then(|| data["ticket"].as_str().map(str::to_owned))
        .flatten();
    Ok((param("nextService").unwrap_or_default(), ticket))
}

/// A browser-style endpoint id: hex with a leading "00", as the portal makes.
fn vpn_device_id() -> String {
    std::iter::once("00".to_owned())
        .chain((0..31).map(|_| format!("{:02x}", rand::random::<u8>())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE},
    };
    use rsa::{Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey, pkcs8::EncodePublicKey};

    #[test]
    fn ephemeral_session_keeps_cookies_in_memory() {
        let client = SchoolClient::new_ephemeral(false).unwrap();
        let url = url::Url::parse(ENTRY).unwrap();
        client
            .jar
            .lock()
            .unwrap()
            .parse("test_session=memory_only; Secure; Path=/", &url)
            .unwrap();
        client.save_session().unwrap();
        assert!(client.session_path.is_none());
        assert_eq!(
            client.jar.lock().unwrap().get_request_values(&url).count(),
            1
        );
    }

    #[test]
    fn platform_session_policy_preserves_existing_files() {
        let dir = std::env::temp_dir().join(format!("seu-session-{}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("session.dpapi");
        let original = b"unreadable-session-from-another-platform";
        std::fs::write(&path, original).unwrap();
        let result = SchoolClient::new(path.clone(), false);
        if storage::persistence_available() {
            assert!(result.is_err());
        } else {
            let client = result.unwrap();
            client.save_session().unwrap();
            assert!(client.session_path.is_none());
        }
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn clearing_the_session_keeps_only_the_trusted_device_cookie() {
        let client = SchoolClient::new_ephemeral(false).unwrap();
        let auth = url::Url::parse("https://auth.seu.edu.cn/auth/casback/casLogin").unwrap();
        let ehall = url::Url::parse(ENTRY).unwrap();
        {
            let mut jar = client.jar.lock().unwrap();
            jar.parse("TRUST_DEVICE_abc=1; Secure; Path=/; Max-Age=2592000", &auth)
                .unwrap();
            jar.parse("TGT=x; Path=/", &auth).unwrap();
            jar.parse("GS_SESSIONID=y; Path=/", &ehall).unwrap();
        }
        client.clear_session().unwrap();
        let jar = client.jar.lock().unwrap();
        let names: Vec<&str> = jar.iter_any().map(|c| c.name()).collect();
        assert_eq!(names, ["TRUST_DEVICE_abc"]);
    }

    #[test]
    fn vpn_callback_reads_next_step_and_report_ticket() {
        // Shape observed 2026-11-11 after the "校内人员" CAS callback.
        let mut u = url::Url::parse("https://vpn.seu.edu.cn/portal/shortcut.html").unwrap();
        u.query_pairs_mut()
            .append_pair("source", "auth_cas")
            .append_pair("dest", "#!/service")
            .append_pair(
                "data",
                r#"{"env":{"need":true,"timing":"pre-login"},"ticket":"tk"}"#,
            )
            .append_pair("nextService", "auth/authCheck");
        assert_eq!(
            vpn_callback(&u).unwrap(),
            ("auth/authCheck".into(), Some("tk".into()))
        );
        let mut u = url::Url::parse("https://vpn.seu.edu.cn/portal/shortcut.html").unwrap();
        u.query_pairs_mut()
            .append_pair("data", r#"{"env":{"need":false},"ticket":"tk"}"#);
        assert_eq!(vpn_callback(&u).unwrap(), (String::new(), None));
        let ehall = url::Url::parse(ENTRY).unwrap();
        assert!(vpn_callback(&ehall).is_err());
        let id = vpn_device_id();
        assert!(id.starts_with("00") && id.len() == 64);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn entry_probe_distinguishes_auth_from_portal() {
        let auth = url::Url::parse("https://auth.seu.edu.cn/dist/#/dist/main/login").unwrap();
        let portal = url::Url::parse("https://vpn.example.edu/portal?x=1").unwrap();
        assert_eq!(classify_entry(302, Some(&auth)), EntryProbe::Auth);
        let vpn = url::Url::parse("https://vpn.seu.edu.cn/login?cas_login=true").unwrap();
        assert_eq!(classify_entry(307, Some(&vpn)), EntryProbe::Auth);
        assert_eq!(
            classify_entry(307, Some(&portal)),
            EntryProbe::Portal("vpn.example.edu".into())
        );
        assert_eq!(classify_entry(200, None), EntryProbe::Open);
        assert_eq!(classify_entry(502, None), EntryProbe::Unexpected(502));
        assert_eq!(classify_entry(302, None), EntryProbe::Unexpected(302));
    }

    #[test]
    fn reads_fragment_service_and_rejects_foreign_redirect() {
        let u=url::Url::parse("https://auth.seu.edu.cn/dist/#/dist/main/login?service=http%3A%2F%2Fehall.seu.edu.cn%2Fgsapp%2Findex.do").unwrap();
        assert_eq!(
            service_from_login_url(&u).unwrap(),
            "http://ehall.seu.edu.cn/gsapp/index.do"
        );
        let u = url::Url::parse(
            "https://auth.seu.edu.cn/dist/#/main/login?service=https%3A%2F%2Fevil.example%2F",
        )
        .unwrap();
        assert!(service_from_login_url(&u).is_err());
        // Observed 2026-10-29 from the VPN "校内人员" login entry.
        let u = url::Url::parse(
            "https://auth.seu.edu.cn/dist/#/dist/main/login?service=https%3A%2F%2Fvpn.seu.edu.cn%3A443%2Fpassport%2Fv1%2Fauth%2Fcas%3FsfDomain%3DCAS-auth",
        )
        .unwrap();
        assert_eq!(
            service_from_login_url(&u).unwrap(),
            "https://vpn.seu.edu.cn:443/passport/v1/auth/cas?sfDomain=CAS-auth"
        );
        assert!(url::Url::parse(VPN_CAS_LOGIN).is_ok_and(|u| login_chain_url(&u)));
        let u = url::Url::parse(
            "https://auth.seu.edu.cn/dist/#/main/login?service=https%3A%2F%2Fauth.seu.edu.cn%2F",
        )
        .unwrap();
        assert!(service_from_login_url(&u).is_err());
    }
    #[test]
    fn accepts_urlsafe_school_rsa_key_and_preserves_leading_zero() {
        let private = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let public = RsaPublicKey::from(&private).to_public_key_der().unwrap();
        let key = URL_SAFE.encode(public.as_bytes());
        let encrypted = encrypt_field(&key, "012345").unwrap();
        assert_eq!(
            private
                .decrypt(Pkcs1v15Encrypt, &STANDARD.decode(encrypted).unwrap())
                .unwrap(),
            b"012345"
        );
    }
}
