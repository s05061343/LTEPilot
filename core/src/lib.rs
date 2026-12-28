pub mod guard;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use reqwest::{cookie::Jar, Client, Url};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Mutex,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
pub type R<T> = Result<T, String>;
pub type Fields = HashMap<String, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub const BANDS: [u8; 5] = [1, 3, 7, 8, 28];
pub const ALL: &str = "7FFFFFFFFFFFFFFF";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Mode {
    pub network_mode: String,
    pub network_band: String,
    #[serde(rename = "LTEBand")]
    pub lte: String,
}
fn number(v: &str) -> R<u64> {
    u64::from_str_radix(v.trim(), 16).map_err(|_| "無效的頻段設定".into())
}
impl Mode {
    pub fn new(mask: &str) -> R<Self> {
        let bits = number(mask)?;
        let supported = BANDS.iter().fold(0u64, |a, b| a | (1 << (*b - 1)));
        if bits == 0 || (mask != ALL && bits & !supported != 0) {
            return Err("請選擇支援的頻段".into());
        }
        Ok(Self {
            network_mode: "03".into(),
            network_band: "3FFFFFFF".into(),
            lte: mask.into(),
        })
    }
    fn validate(&self) -> R<()> {
        number(&self.network_mode)?;
        number(&self.network_band)?;
        number(&self.lte)?;
        Ok(())
    }
    pub fn summary(&self) -> String {
        format!(
            "模式 {} / NetworkBand {} / LTEBand {}",
            self.network_mode, self.network_band, self.lte
        )
    }
    pub fn matches(&self, m: &Self, strict: bool) -> bool {
        number(&self.network_mode) == number(&m.network_mode)
            && (!strict && number(&self.network_mode) == Ok(3)
                || number(&self.network_band) == number(&m.network_band))
            && number(&self.lte) == number(&m.lte)
    }
}
#[derive(Debug, Serialize)]
pub struct Verification {
    pub mode: Option<Mode>,
    #[serde(skip)]
    pub expected: Mode,
    pub message: String,
    pub verified: bool,
}
impl Verification {
    pub fn confirmed(expected: &Mode, actual: Mode, status: &str) -> Self {
        let message = format!(
            "{status} · 目標模式 {} / LTEBand {} · 回讀 {}",
            expected.network_mode,
            expected.lte,
            actual.summary()
        );
        Self {
            expected: expected.clone(),
            mode: Some(actual),
            message,
            verified: true,
        }
    }
    pub fn pending(expected: &Mode, read: R<Mode>) -> Self {
        let detail = match &read {
            Ok(m) => format!("設定不符 · 回讀 {}", m.summary()),
            Err(e) => format!("無法回讀 · {e}"),
        };
        Self {
            expected: expected.clone(),
            mode: read.ok(),
            message: format!("{detail} · 預期 {}", expected.summary()),
            verified: false,
        }
    }
    pub fn into_result(self) -> R<Mode> {
        self.mode.filter(|_| self.verified).ok_or(self.message)
    }
}
fn encode(user: &str, pw: &str, token: &str, kind: &str) -> R<String> {
    fn hash(s: &str) -> String {
        B64.encode(format!("{:x}", Sha256::digest(s.as_bytes())))
    }
    match kind {
        "4" => Ok(hash(&format!("{}{}{}", user, hash(pw), token))),
        "0" | "1" | "2" | "3" => Ok(B64.encode(pw)),
        _ => Err("未知的登入類型".into()),
    }
}
fn parse(raw: &str) -> R<Fields> {
    let xml = raw.trim_start_matches('\u{feff}').trim();
    let mut reader = quick_xml::Reader::from_str(xml);
    let root = loop {
        match reader.read_event().map_err(err)? {
            quick_xml::events::Event::Start(e) => break e.name().as_ref().to_vec(),
            quick_xml::events::Event::Eof => return Err("空白回應".into()),
            _ => {}
        }
    };
    if root != b"response" && root != b"error" {
        return Err("裝置未回傳 Huawei XML".into());
    }
    let f: Fields = quick_xml::de::from_str(xml).map_err(err)?;
    if root == b"error" {
        return Err(format!(
            "Huawei API {}",
            f.get("code").map(String::as_str).unwrap_or("?")
        ));
    }
    Ok(f)
}
struct Transport {
    client: Client,
    jar: Arc<Jar>,
}
impl Transport {
    fn new() -> R<Self> {
        let jar = Arc::new(Jar::default());
        let client = Client::builder()
            .cookie_provider(jar.clone())
            .no_proxy()
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(err)?;
        Ok(Self { client, jar })
    }
}
pub struct Router {
    rejected: AtomicBool,
    base: Url,
    transport: Mutex<Transport>,
    retry: Mutex<Option<(Instant, u64)>>,
    user: String,
    password: String,
    db: PathBuf,
}
impl Router {
    pub fn new(addr: &str, user: String, password: String, db: PathBuf) -> R<Self> {
        let base = Url::parse(addr.trim()).map_err(err)?;
        if !matches!(base.scheme(), "http" | "https")
            || !matches!(base.host_str().and_then(|h|h.parse::<std::net::Ipv4Addr>().ok()),Some(ip) if ip.is_private()||ip.is_loopback())
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err("請使用區網 IPv4 位址，例如 http://192.168.7.1".into());
        }
        let s = Self {
            rejected: AtomicBool::new(false),
            base,
            transport: Mutex::new(Transport::new()?),
            retry: Mutex::new(None),
            user,
            password,
            db,
        };
        s.sql()?.execute_batch("CREATE TABLE IF NOT EXISTS samples (id INTEGER PRIMARY KEY, host TEXT, data TEXT); CREATE TABLE IF NOT EXISTS recovery (host TEXT PRIMARY KEY, data TEXT);").map_err(err)?;
        Ok(s)
    }
    fn sql(&self) -> R<Connection> {
        Connection::open(&self.db).map_err(err)
    }
    async fn get(&self, path: &str) -> R<Fields> {
        let raw = self
            .http()
            .get(self.base.join(path).map_err(err)?)
            .send()
            .await
            .map_err(err)?
            .error_for_status()
            .map_err(err)?
            .text()
            .await
            .map_err(err)?;
        parse(&raw)
    }
    async fn token(&self) -> R<String> {
        let f = self.get("/api/webserver/SesTokInfo").await?;
        if let Some(s) = f.get("SesInfo").filter(|s| s.starts_with("SessionID=")) {
            self.transport
                .lock()
                .unwrap()
                .jar
                .add_cookie_str(&format!("{}; Path=/", s), &self.base)
        }
        f.get("TokInfo")
            .filter(|t| !t.is_empty())
            .cloned()
            .ok_or("缺少 Token".into())
    }
    async fn post(&self, path: &str, token: &str, body: String) -> R<()> {
        let raw = self
            .http()
            .post(self.base.join(path).map_err(err)?)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("__RequestVerificationToken", token)
            .header("Content-Type", "application/xml")
            .body(body)
            .send()
            .await
            .map_err(err)?
            .error_for_status()
            .map_err(err)?
            .text()
            .await
            .map_err(err)?;
        let f = parse(&raw)?;
        if f.get("$text").is_some_and(|v| v.trim() == "OK") {
            Ok(())
        } else {
            Err("路由器未確認寫入".into())
        }
    }
    fn http(&self) -> Client {
        self.transport.lock().unwrap().client.clone()
    }
    pub fn reconnecting(&self) -> bool {
        self.retry.lock().unwrap().is_some()
    }
    fn defer(&self) {
        let mut retry = self.retry.lock().unwrap();
        let seconds = retry.map_or(5, |(_, n)| (n * 2).min(60));
        *retry = Some((Instant::now() + Duration::from_secs(seconds), seconds));
    }
    pub async fn login(&self) -> R<()> {
        if self
            .retry
            .lock()
            .unwrap()
            .is_some_and(|(due, _)| Instant::now() < due)
        {
            return Err("等待自動重連".into());
        }
        let result = self.authenticate().await;
        if result.is_err()
            && !self.rejected()
            && result.as_ref().err().map(String::as_str) != Some("未知的登入類型")
        {
            self.defer()
        } else {
            *self.retry.lock().unwrap() = None
        }
        result
    }
    async fn authenticate(&self) -> R<()> {
        if self.rejected.load(Ordering::SeqCst) {
            return Err("帳號認證已停止，請手動登入".into());
        }
        for round in 0..2 {
            // A new token must never be paired with cookies from an expired session.
            *self.transport.lock().unwrap() = Transport::new()?;
            let state = match self.get("/api/user/state-login").await {
                Ok(v) => v,
                Err(_) if round == 0 => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    continue;
                }
                Err(e) => return Err(format!("讀取登入方式失敗 · {e}")),
            };
            // Some older HiLink firmwares omit password_type in a valid response.
            let kind = state
                .get("password_type")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("4");
            let tok = match self.token().await {
                Ok(t) => t,
                Err(_) if round == 0 => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    continue;
                }
                Err(e) => return Err(format!("取得 Session / Token 失敗 · {e}")),
            };
            let pw = encode(&self.user, &self.password, &tok, kind)?;
            let u = quick_xml::escape::escape(&self.user);
            let body=format!("<request><Username>{u}</Username><Password>{pw}</Password><password_type>{kind}</password_type></request>");
            match self.post("/api/user/login", &tok, body).await {
                Ok(()) => return Ok(()),
                Err(e) if round == 0 && expired(&e) => {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
                Err(e)
                    if matches!(
                        e.as_str(),
                        "Huawei API 108001"
                            | "Huawei API 108002"
                            | "Huawei API 108006"
                            | "Huawei API 108007"
                            | "Huawei API 115002"
                    ) =>
                {
                    self.rejected.store(true, Ordering::SeqCst);
                    return Err(format!("帳號認證已停止，請確認帳密或帳號狀態 · {e}"));
                }
                Err(e) => return Err(e),
            }
        }
        Err("登入流程中斷".into())
    }
    pub fn rejected(&self) -> bool {
        self.rejected.load(Ordering::SeqCst)
    }
    async fn read(&self, path: &str) -> R<Fields> {
        if self.rejected() {
            return Err("帳號認證已停止，請手動登入".into());
        }
        // Monitoring and guard operations share this deadline under the device lock.
        let retry = self.reconnecting();
        if retry {
            self.login().await?
        }
        let mut result = self.get(path).await;
        if !retry && result.as_ref().is_err_and(|e| expired(e)) {
            self.login().await?;
            result = self.get(path).await;
        }
        if result.as_ref().is_err_and(|e| expired(e)) {
            self.defer()
        }
        result
    }
    pub async fn mode(&self) -> R<Mode> {
        let f = self
            .read("/api/net/net-mode")
            .await
            .map_err(|e| format!("讀取頻段設定失敗 · {e}"))?;
        let m: Mode = serde_json::from_value(json!(f)).map_err(err)?;
        m.validate()?;
        Ok(m)
    }
    async fn write_mode(&self, m: &Mode) -> R<()> {
        let body = quick_xml::se::to_string_with_root("request", m).map_err(err)?;
        for i in 0..2 {
            let response = match self.token().await {
                Ok(tok) => self.post("/api/net/net-mode", &tok, body.clone()).await,
                Err(e) => Err(e),
            };
            match response {
                Err(e) if i == 0 && e == "Huawei API 125001" => continue,
                Err(e) if i == 0 && expired(&e) => self.login().await?,
                Err(e) if expired(&e) => {
                    self.defer();
                    return Err(e);
                }
                result => return result,
            }
        }
        Err("請重新登入".into())
    }
    // Manual LTE selection owns only NetworkMode and LTEBand. Restoring a
    // saved configuration, including its original NetworkBand, is stricter.
    pub async fn apply(&self, m: &Mode, strict: bool) -> R<Verification> {
        m.validate()?;
        let current = self
            .mode()
            .await
            .map_err(|e| format!("寫入前無法讀取，未送出變更 · {e}"))?;
        if m.matches(&current, strict) {
            return Ok(Verification::confirmed(
                m,
                current,
                "設定已符合，未重複寫入",
            ));
        }
        let mut request = m.clone();
        if !strict {
            request.network_band = current.network_band.clone()
        }
        self.write_mode(&request)
            .await
            .map_err(|e| format!("寫入未成功確認 · {} · {e}", request.summary()))?;
        let mut last = Err("未收到有效設定".to_string());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        for delay in [500, 500, 1000, 1000, 1500, 2000, 2000, 2500] {
            if tokio::time::timeout_at(deadline, tokio::time::sleep(Duration::from_millis(delay)))
                .await
                .is_err()
            {
                break;
            }
            match tokio::time::timeout_at(deadline, self.mode()).await {
                Ok(Ok(actual)) if request.matches(&actual, strict) => {
                    return Ok(Verification::confirmed(&request, actual, "寫入已確認"))
                }
                Ok(result) => last = result,
                Err(_) => {
                    last = Err("12 秒未完成回讀".into());
                    break;
                }
            }
            if self.rejected() {
                break;
            }
        }
        Ok(Verification::pending(&request, last))
    }
    pub async fn set(&self, m: &Mode) -> R<()> {
        self.apply(m, true).await?.into_result().map(|_| ())
    }
    pub async fn sample(&self) -> R<Value> {
        let f = self.read("/api/device/signal").await?;
        let status = self.read("/api/monitoring/status").await?;
        let mut v = json!({"time":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(err)?.as_millis(),"network":status.get("CurrentNetworkType")});
        for k in [
            "band",
            "rsrp",
            "rsrq",
            "sinr",
            "rssi",
            "dlbandwidth",
            "cell_id",
            "pci",
            "mcs",
            "mcsDownCarrier1Code0",
            "mcsDownCarrier1Code1",
        ] {
            v[k] = json!(f.get(k))
        }
        let db = self.sql()?;
        db.execute(
            "INSERT INTO samples(host,data) VALUES(?1,?2)",
            [self.base.as_str(), &v.to_string()],
        )
        .map_err(err)?;
        db.execute(
            "DELETE FROM samples WHERE id <= (SELECT max(id)-30000 FROM samples)",
            [],
        )
        .map_err(err)?;
        Ok(v)
    }
    pub fn history(&self) -> R<Vec<Value>> {
        let db = self.sql()?;
        let mut q = db
            .prepare("SELECT data FROM samples WHERE host=? ORDER BY id DESC LIMIT 30000")
            .map_err(err)?;
        let rows = q
            .query_map([self.base.as_str()], |r| r.get::<_, String>(0))
            .map_err(err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(serde_json::from_str(&r.map_err(err)?).map_err(err)?)
        }
        out.reverse();
        Ok(out)
    }
    pub fn pending(&self) -> R<Option<Mode>> {
        use rusqlite::OptionalExtension;
        let data: Option<String> = self
            .sql()?
            .query_row(
                "SELECT data FROM recovery WHERE host=?",
                [self.base.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        data.map(|s| serde_json::from_str(&s).map_err(err))
            .transpose()
    }
    pub async fn recover(&self) -> R<()> {
        let m = self.pending()?.ok_or("無待還原設定")?;
        self.set(&m).await?;
        self.sql()?
            .execute("DELETE FROM recovery WHERE host=?", [self.base.as_str()])
            .map_err(err)?;
        Ok(())
    }
    pub async fn scan(&self, cancel: &AtomicBool, wait: u64, emit: impl Fn(Value)) -> R<()> {
        let old = self.mode().await?;
        self.sql()?
            .execute(
                "INSERT INTO recovery(host,data) VALUES(?1,?2)",
                [self.base.as_str(), &json!(old).to_string()],
            )
            .map_err(err)?;
        for b in BANDS {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            emit(json!({"band":b,"phase":"start"}));
            let result = async {
                self.apply(&Mode::new(&format!("{:X}", 1u64 << (b - 1)))?, false)
                    .await?
                    .into_result()?;
                for _ in 0..wait.clamp(5, 120) * 5 {
                    if cancel.load(Ordering::SeqCst) {
                        return Err("已取消".to_string());
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await
                }
                self.sample().await
            }
            .await;
            match result {
                Ok(v) => emit(json!({"band":b,"phase":"done","sample":v})),
                Err(e) => {
                    emit(json!({"band":b,"phase":"error","error":e}));
                    break;
                }
            }
        }
        emit(json!({"phase":"restore"}));
        self.recover()
            .await
            .map_err(|e| format!("還原未確認，請重新連線並重試。{e}"))
    }
}
fn expired(e: &str) -> bool {
    matches!(
        e,
        "Huawei API 125001" | "Huawei API 125002" | "Huawei API 125003" | "Huawei API 100003"
    )
}
