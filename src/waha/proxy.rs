//! WAHA proxy info and probes (`core/proxy/*`): one-off checks of a proxy
//! config that never touch a running session. A probe measures or fails;
//! a failure becomes `ok: false` with a typed `ProxyProbeError`.

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::error::{WahaError, WahaResult};
use crate::wa::proxy::{ConnectRefused, ProxyDialer, ProxyUrl, connect_proxy, tls_client};

pub const SCHEMES: [&str; 3] = ["http", "https", "socks5"];
pub const DEFAULT_TIMEOUT: u64 = 10_000;
pub const DEFAULT_HTTP_URL: &str = "https://web.whatsapp.com/";
pub const DEFAULT_EXIT_IP_URL: &str = "https://ifconfig.me/ip";
pub const DEFAULT_WS_URL: &str = "wss://echo.websocket.org";
pub const DEFAULT_WS_DURATION: u64 = 40_000;
/// What an HTTP probe keeps of the answer.
const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// `ProxyConfig`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProxyConfig {
    pub scheme: Option<String>,
    pub server: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl ProxyConfig {
    /// WAHA `getProxyUrl`: the scheme (http by default) and the credentials;
    /// a server that carries a scheme keeps it. 422 like `ProxyError` /
    /// `UnsupportedProxySchemeError`.
    pub fn url(&self) -> WahaResult<url::Url> {
        let mut server = self.server.trim().to_owned();
        if !server.contains("://") {
            let scheme = self.scheme.as_deref().filter(|s| !s.is_empty());
            server = format!("{}://{server}", scheme.unwrap_or("http"));
        }
        let mut url = url::Url::parse(&server).map_err(|e| {
            WahaError::unprocessable(format!("Invalid proxy server '{server}': {e}"))
        })?;
        if !SCHEMES.contains(&url.scheme()) {
            return Err(WahaError::unprocessable(format!(
                "Unsupported proxy scheme '{}' - use one of {}",
                url.scheme(),
                SCHEMES.join(", ")
            )));
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(WahaError::unprocessable(format!(
                "Invalid proxy server '{server}': Invalid URL"
            )));
        }
        let enc = |v: &str| {
            percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
        };
        if let Some(user) = self.username.as_deref().filter(|u| !u.is_empty()) {
            let _ = url.set_username(&enc(user));
        }
        if let Some(pass) = self.password.as_deref().filter(|p| !p.is_empty()) {
            let _ = url.set_password(Some(&enc(pass)));
        }
        Ok(url)
    }

    fn dial_url(&self) -> WahaResult<ProxyUrl> {
        let url = self.url()?;
        ProxyUrl::parse(url.as_str()).map_err(|e| {
            WahaError::unprocessable(format!("Invalid proxy server '{}': {e}", self.server))
        })
    }
}

/// `ProxyInfo`: the URL without credentials and where it came from.
pub fn info(proxy: &ProxyConfig, source: &str) -> WahaResult<Value> {
    let mut url = proxy.url()?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Ok(json!({
        "source": source,
        "url": url.as_str(),
        "username": proxy.username.as_deref().filter(|u| !u.is_empty()),
    }))
}

/// Why a probe failed.
#[derive(Debug)]
enum Failure {
    Invalid(String),
    Timeout(u64),
    Disconnected { alive: u64, code: u16 },
    Other(anyhow::Error),
}

impl From<anyhow::Error> for Failure {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

impl From<WahaError> for Failure {
    fn from(e: WahaError) -> Self {
        let message = e.body["message"].as_str().unwrap_or_default().to_owned();
        Self::Invalid(message)
    }
}

/// WAHA `toProbeError`.
fn probe_error(failure: &Failure) -> Value {
    let (code, message) = match failure {
        Failure::Invalid(m) => ("PROXY_INVALID", m.clone()),
        Failure::Timeout(ms) => ("PROXY_TIMEOUT", format!("No answer in {ms} ms")),
        Failure::Disconnected { alive, code } => (
            "PROXY_DISCONNECTED",
            format!("The connection closed after {alive} ms (code {code})"),
        ),
        Failure::Other(e) => classify(e),
    };
    json!({"code": code, "message": message})
}

fn classify(e: &anyhow::Error) -> (&'static str, String) {
    if let Some(refused) = e.downcast_ref::<ConnectRefused>() {
        return if refused.status == 407 {
            (
                "PROXY_AUTH_FAILED",
                "The proxy refused the username or password (407)".to_owned(),
            )
        } else {
            (
                "PROXY_REJECTED",
                format!(
                    "The proxy refused to connect to the target ({})",
                    refused.status
                ),
            )
        };
    }
    let message = format!("{e:#}");
    if let Some(io) = e.chain().find_map(|c| c.downcast_ref::<std::io::Error>()) {
        use std::io::ErrorKind;
        match io.kind() {
            ErrorKind::ConnectionRefused => {
                return (
                    "PROXY_CONNECTION_REFUSED",
                    format!("The proxy refused the connection: {message}"),
                );
            }
            ErrorKind::TimedOut => return ("PROXY_TIMEOUT", message),
            _ => {}
        }
        let text = io.to_string();
        if text.contains("lookup address") || text.contains("not known") {
            return (
                "PROXY_HOST_NOT_FOUND",
                format!("Could not resolve the host: {message}"),
            );
        }
    }
    let lower = message.to_lowercase();
    if lower.contains("timed out") || lower.contains("time out") {
        ("PROXY_TIMEOUT", message)
    } else if lower.contains("authentication") {
        (
            "PROXY_AUTH_FAILED",
            format!("The proxy refused the username or password: {message}"),
        )
    } else if lower.contains("socks") {
        ("PROXY_REJECTED", message)
    } else {
        ("PROXY_FAILED", message)
    }
}

async fn within<T>(ms: u64, fut: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    tokio::time::timeout(Duration::from_millis(ms), fut)
        .await
        .unwrap_or(Err(Failure::Timeout(ms)))
}

fn millis(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

/// `probe/connect`: DNS, TCP and (for https) TLS to the proxy itself.
pub async fn connect(proxy: &ProxyConfig, timeout: u64) -> Value {
    let run = async {
        let url = proxy.dial_url()?;
        let started = Instant::now();
        let (_stream, peer) = connect_proxy(&url).await?;
        Ok::<_, Failure>((millis(started), peer))
    };
    match within(timeout, run).await {
        Ok((latency, peer)) => json!({
            "ok": true,
            "latency": latency,
            "address": peer.ip().to_string(),
            "port": peer.port(),
            "error": null,
        }),
        Err(f) => json!({
            "ok": false,
            "latency": null,
            "address": null,
            "port": null,
            "error": probe_error(&f),
        }),
    }
}

/// `host`, `port` and whether the target is TLS, for http(s) and ws(s) URLs.
fn target(raw: &str) -> anyhow::Result<(url::Url, String, u16, bool)> {
    let url = url::Url::parse(raw)?;
    let secure = matches!(url.scheme(), "https" | "wss");
    let host = match url.host() {
        Some(url::Host::Domain(d)) => d.to_owned(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => anyhow::bail!("Invalid URL: {raw}"),
    };
    let port = url.port().unwrap_or(if secure { 443 } else { 80 });
    Ok((url, host, port, secure))
}

type Stream = crate::wa::sdk::transport::BoxedStream;

/// A tunnel through the proxy to the URL's server, with TLS on top for
/// https/wss targets.
async fn open(proxy: &ProxyUrl, host: &str, port: u16, secure: bool) -> anyhow::Result<Stream> {
    let dialer = ProxyDialer::new(std::sync::Arc::new(proxy.clone()));
    let stream = dialer.tunnel(host, port).await?;
    if secure {
        return tls_client(host, stream).await;
    }
    Ok(stream)
}

pub struct HttpAnswer {
    pub status: u16,
    pub body: String,
}

/// One HTTP/1.1 request through the proxy (curl-like agent, `text/plain`
/// so IP lookups answer a bare IP). Keeps the first 16 KB of the body.
async fn request(proxy: &ProxyUrl, method: &str, raw: &str) -> anyhow::Result<HttpAnswer> {
    let (url, host, port, secure) = target(raw)?;
    let mut stream = open(proxy, &host, port, secure).await?;
    let authority = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_owned(),
    };
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: curl/8.0.0\r\nAccept: text/plain\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;
    read_response(&mut stream, method == "HEAD").await
}

/// Reads a response head, then the body (`Content-Length`, chunked or until
/// close), up to [`MAX_BODY_BYTES`].
async fn read_response<S: AsyncRead + Unpin>(
    s: &mut S,
    head_only: bool,
) -> anyhow::Result<HttpAnswer> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD_BYTES {
            anyhow::bail!("response header too large");
        }
        let n = s.read(&mut chunk).await?;
        if n == 0 {
            anyhow::bail!("socket hang up");
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP response"))?;
    if head_only || status == 204 || status == 304 {
        return Ok(HttpAnswer {
            status,
            body: String::new(),
        });
    }
    let header = |name: &str| {
        head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    };
    let chunked = header("transfer-encoding").is_some_and(|v| v.to_lowercase().contains("chunked"));
    let length = header("content-length").and_then(|v| v.parse::<usize>().ok());
    let mut raw = buf[head_end..].to_vec();
    // Read what the body needs, without holding the connection for more
    // than the kept 16 KB (plus chunk framing).
    let want = match (chunked, length) {
        (false, Some(n)) => Some(n.min(MAX_BODY_BYTES)),
        _ => None,
    };
    loop {
        if want.is_some_and(|w| raw.len() >= w) {
            break;
        }
        if chunked && (raw.len() > MAX_BODY_BYTES * 2 || raw.windows(5).any(|w| w == b"0\r\n\r\n"))
        {
            break;
        }
        if want.is_none() && !chunked && raw.len() >= MAX_BODY_BYTES {
            break;
        }
        match s.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // A close without TLS close_notify still ends the body.
            Err(_) if !raw.is_empty() => break,
            Err(e) => return Err(e.into()),
        }
    }
    let mut body = if chunked { dechunk(&raw) } else { raw };
    body.truncate(MAX_BODY_BYTES);
    Ok(HttpAnswer {
        status,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

/// The data of a chunked body, as far as it is complete.
fn dechunk(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = raw.windows(2).position(|w| w == b"\r\n") {
        let size_text = String::from_utf8_lossy(&raw[..eol]);
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = eol + 2;
        let end = (start + size).min(raw.len());
        out.extend_from_slice(&raw[start..end]);
        if end < start + size || end + 2 > raw.len() {
            break;
        }
        raw = &raw[end + 2..];
    }
    out
}

/// `probe/http`.
pub async fn http(proxy: &ProxyConfig, url: &str, method: &str, timeout: u64) -> Value {
    let run = async {
        let dial = proxy.dial_url()?;
        let started = Instant::now();
        let answer = request(&dial, method, url).await?;
        Ok::<_, Failure>((answer, millis(started)))
    };
    match within(timeout, run).await {
        Ok((answer, latency)) => json!({
            "ok": true,
            "url": url,
            "method": method,
            "status": answer.status,
            "latency": latency,
            "body": answer.body,
            "error": null,
        }),
        Err(f) => json!({
            "ok": false,
            "url": url,
            "method": method,
            "status": null,
            "latency": null,
            "body": null,
            "error": probe_error(&f),
        }),
    }
}

/// WAHA `parseExitIp`: JSON with `ip`, an `ip=` line, or the plain IP.
pub fn parse_exit_ip(body: &str) -> Option<String> {
    let is_ip = |s: &str| s.parse::<std::net::IpAddr>().is_ok();
    if let Ok(v) = serde_json::from_str::<Value>(body)
        && let Some(ip) = v.get("ip").and_then(Value::as_str)
        && is_ip(ip)
    {
        return Some(ip.to_owned());
    }
    if let Some(line) = body.split('\n').find(|l| l.starts_with("ip=")) {
        let traced = line["ip=".len()..].trim();
        if is_ip(traced) {
            return Some(traced.to_owned());
        }
    }
    let plain = body.trim();
    is_ip(plain).then(|| plain.to_owned())
}

/// `probe/exit-ip`.
pub async fn exit_ip(proxy: &ProxyConfig, url: &str, timeout: u64) -> Value {
    let run = async {
        let dial = proxy.dial_url()?;
        let answer = request(&dial, "GET", url).await?;
        parse_exit_ip(&answer.body).ok_or_else(|| {
            Failure::Other(anyhow::anyhow!(
                "No IP in the answer from {url} ({})",
                answer.status
            ))
        })
    };
    match within(timeout, run).await {
        Ok(ip) => json!({"ok": true, "ip": ip, "url": url, "error": null}),
        Err(f) => json!({"ok": false, "ip": null, "url": url, "error": probe_error(&f)}),
    }
}

pub struct WsProbe {
    pub url: String,
    pub timeout: u64,
    pub duration: u64,
    pub ping_interval: u64,
}

/// `probe/websocket`: opens the WebSocket through the proxy (within the
/// timeout) and holds it for the duration, sending `ping` every
/// `ping_interval` ms (0 = idle).
pub async fn websocket(proxy: &ProxyConfig, p: &WsProbe) -> Value {
    let (mut sent, mut received) = (0u64, 0u64);
    let result: Result<u64, Failure> = async {
        let dial = proxy.dial_url()?;
        let mut ws = within(p.timeout, async {
            let (_, host, port, secure) = target(&p.url)?;
            let stream = open(&dial, &host, port, secure).await?;
            let (ws, _) = tokio_tungstenite::client_async(p.url.as_str(), stream)
                .await
                .map_err(anyhow::Error::from)?;
            Ok(ws)
        })
        .await?;
        let opened = Instant::now();
        let hold = tokio::time::sleep(Duration::from_millis(p.duration));
        tokio::pin!(hold);
        let mut ticker = (p.ping_interval > 0).then(|| {
            let every = Duration::from_millis(p.ping_interval);
            tokio::time::interval_at(tokio::time::Instant::now() + every, every)
        });
        loop {
            tokio::select! {
                _ = &mut hold => {
                    let _ = ws.close(None).await;
                    return Ok(millis(opened));
                }
                _ = async { ticker.as_mut().expect("ticker").tick().await }, if ticker.is_some() => {
                    if ws.send(tokio_tungstenite::tungstenite::Message::text("ping")).await.is_ok() {
                        sent += 1;
                    }
                }
                frame = ws.next() => {
                    use tokio_tungstenite::tungstenite::Message;
                    match frame {
                        Some(Ok(Message::Text(_) | Message::Binary(_))) => received += 1,
                        Some(Ok(Message::Close(close))) => {
                            let code = close.map_or(1005, |c| u16::from(c.code));
                            return Err(Failure::Disconnected { alive: millis(opened), code });
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => return Err(Failure::Other(e.into())),
                        None => return Err(Failure::Disconnected { alive: millis(opened), code: 1006 }),
                    }
                }
            }
        }
    }
    .await;
    match result {
        Ok(alive) => json!({
            "ok": true,
            "url": p.url,
            "duration": alive,
            "sent": sent,
            "received": received,
            "error": null,
        }),
        Err(f) => {
            let duration = match &f {
                Failure::Disconnected { alive, .. } => json!(alive),
                _ => Value::Null,
            };
            json!({
                "ok": false,
                "url": p.url,
                "duration": duration,
                "sent": sent,
                "received": received,
                "error": probe_error(&f),
            })
        }
    }
}

/// class-validator messages for a probe body (`WAHAValidationPipe`).
pub struct Checks(Vec<String>);

impl Checks {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    /// `@IsOptional() @IsInt() @Min(min) @Max(max)`, with its default.
    pub fn int(&mut self, body: &Value, field: &str, min: i64, max: i64, default: u64) -> u64 {
        let v = &body[field];
        if v.is_null() {
            return default;
        }
        let int = v.as_f64().filter(|n| n.fract() == 0.0).map(|n| n as i64);
        let Some(n) = int else {
            self.0.extend([
                format!("{field} must not be greater than {max}"),
                format!("{field} must not be less than {min}"),
                format!("{field} must be an integer number"),
            ]);
            return default;
        };
        if n > max {
            self.0
                .push(format!("{field} must not be greater than {max}"));
        }
        if n < min {
            self.0.push(format!("{field} must not be less than {min}"));
        }
        n.max(0) as u64
    }

    /// `@IsOptional() @IsUrl({protocols})`.
    pub fn url(&mut self, body: &Value, field: &str, protocols: &[&str], default: &str) -> String {
        let v = &body[field];
        if v.is_null() {
            return default.to_owned();
        }
        let ok = v.as_str().is_some_and(|s| {
            url::Url::parse(s).is_ok_and(|u| {
                protocols.contains(&u.scheme()) && u.host_str().is_some_and(|h| !h.is_empty())
            })
        });
        if !ok {
            self.0.push(format!("{field} must be a URL address"));
            return default.to_owned();
        }
        v.as_str().unwrap_or(default).to_owned()
    }

    /// `@IsOptional() @IsEnum`.
    pub fn one_of(&mut self, body: &Value, field: &str, values: &[&str], default: &str) -> String {
        let v = &body[field];
        if v.is_null() {
            return default.to_owned();
        }
        match v.as_str().filter(|s| values.contains(s)) {
            Some(s) => s.to_owned(),
            None => {
                self.0.push(format!(
                    "{field} must be one of the following values: {}",
                    values.join(", ")
                ));
                default.to_owned()
            }
        }
    }

    /// `proxy`: `@IsDefined() @ValidateNested()` of `ProxyConfig`.
    pub fn proxy(&mut self, body: &Value) -> ProxyConfig {
        let p = &body["proxy"];
        if p.is_null() {
            self.0
                .push("proxy should not be null or undefined".to_owned());
            return ProxyConfig::default();
        }
        if !p.is_object() {
            self.0
                .push("nested property proxy must be either object or array".to_owned());
            return ProxyConfig::default();
        }
        let optional = |checks: &mut Self, key: &str| match &p[key] {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            _ => {
                checks.0.push(format!("proxy.{key} must be a string"));
                None
            }
        };
        let scheme = match &p["scheme"] {
            Value::Null => None,
            v => match v.as_str().filter(|s| SCHEMES.contains(s)) {
                Some(s) => Some(s.to_owned()),
                None => {
                    self.0.push(format!(
                        "proxy.scheme must be one of the following values: {}",
                        SCHEMES.join(", ")
                    ));
                    None
                }
            },
        };
        let server = match &p["server"] {
            Value::String(s) => s.clone(),
            _ => {
                self.0.push("proxy.server must be a string".to_owned());
                String::new()
            }
        };
        let username = optional(self, "username");
        let password = optional(self, "password");
        ProxyConfig {
            scheme,
            server,
            username,
            password,
        }
    }

    /// The NestJS 400 when any check failed.
    pub fn done(self) -> WahaResult<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        Err(WahaError::object(
            StatusCode::BAD_REQUEST,
            json!({"statusCode": 400, "message": self.0, "error": "Bad Request"}),
        ))
    }
}

impl Default for Checks {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    fn cfg(server: &str) -> ProxyConfig {
        ProxyConfig {
            server: server.into(),
            ..Default::default()
        }
    }

    #[test]
    fn info_strips_credentials_like_node_url() {
        let p = ProxyConfig {
            scheme: None,
            server: "proxy.example.com:3128".into(),
            username: Some("u".into()),
            password: Some("p@ss".into()),
        };
        assert_eq!(
            info(&p, "request").unwrap(),
            json!({"source": "request", "url": "http://proxy.example.com:3128/", "username": "u"})
        );
        let socks = ProxyConfig {
            scheme: Some("socks5".into()),
            ..cfg("h:1080")
        };
        assert_eq!(info(&socks, "session").unwrap()["url"], "socks5://h:1080");
        assert_eq!(
            info(&cfg("https://h:443"), "environment").unwrap()["url"],
            "https://h/"
        );
        assert!(info(&cfg("h:1"), "request").unwrap()["username"].is_null());
        assert_eq!(
            cfg("p").url().unwrap().as_str(),
            "http://p/",
            "scheme defaults to http"
        );
        let with = ProxyConfig {
            username: Some("u".into()),
            password: Some("p@ss".into()),
            ..cfg("h:1")
        };
        assert_eq!(with.url().unwrap().as_str(), "http://u:p%40ss@h:1/");
    }

    #[test]
    fn invalid_proxy_is_422() {
        let e = info(&cfg("ftp://h:1"), "request").unwrap_err();
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            e.body["message"],
            "Unsupported proxy scheme 'ftp' - use one of http, https, socks5"
        );
        let e = info(&cfg("http://"), "request").unwrap_err();
        assert_eq!(e.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            e.body["message"]
                .as_str()
                .unwrap()
                .starts_with("Invalid proxy server 'http://'")
        );
    }

    #[test]
    fn exit_ip_answers() {
        assert_eq!(
            parse_exit_ip("203.0.113.10\n").as_deref(),
            Some("203.0.113.10")
        );
        assert_eq!(
            parse_exit_ip(r#"{"ip": "2001:db8::1", "city": "x"}"#).as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(
            parse_exit_ip("fl=1\nh=x\nip=198.51.100.7\nts=1").as_deref(),
            Some("198.51.100.7")
        );
        assert_eq!(parse_exit_ip("<html>blocked</html>"), None);
    }

    #[test]
    fn chunked_bodies() {
        assert_eq!(
            dechunk(b"5\r\nhello\r\n6;x=y\r\n world\r\n0\r\n\r\n"),
            b"hello world"
        );
        assert_eq!(dechunk(b"5\r\nhel"), b"hel");
    }

    #[test]
    fn validation_messages() {
        let mut c = Checks::new();
        let body = json!({"proxy": {"scheme": "ftp", "server": 1}, "timeout": 500, "method": "POST", "url": "nope"});
        c.proxy(&body);
        assert_eq!(c.int(&body, "timeout", 1_000, 60_000, DEFAULT_TIMEOUT), 500);
        c.one_of(&body, "method", &["GET", "HEAD"], "HEAD");
        c.url(&body, "url", &["http", "https"], DEFAULT_HTTP_URL);
        let e = c.done().unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            e.body["message"],
            json!([
                "proxy.scheme must be one of the following values: http, https, socks5",
                "proxy.server must be a string",
                "timeout must not be less than 1000",
                "method must be one of the following values: GET, HEAD",
                "url must be a URL address",
            ])
        );
        let mut c = Checks::new();
        c.proxy(&json!({}));
        assert_eq!(
            c.done().unwrap_err().body["message"],
            json!(["proxy should not be null or undefined"])
        );
        let mut c = Checks::new();
        let ok = json!({"proxy": {"server": "h:1"}});
        let p = c.proxy(&ok);
        assert_eq!(
            c.int(&ok, "timeout", 1_000, 60_000, DEFAULT_TIMEOUT),
            10_000
        );
        assert_eq!(
            c.url(&ok, "url", &["ws", "wss"], DEFAULT_WS_URL),
            DEFAULT_WS_URL
        );
        assert!(c.done().is_ok());
        assert_eq!(p.server, "h:1");
    }

    /// A fake HTTP proxy: answers `CONNECT` with `connect_reply`, then plays
    /// the origin with `origin_reply` on the same socket.
    async fn fake_proxy(connect_reply: &'static str, origin_reply: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    while !buf.ends_with(b"\r\n\r\n") {
                        let Ok(b) = sock.read_u8().await else { return };
                        buf.push(b);
                    }
                    sock.write_all(connect_reply.as_bytes()).await.unwrap();
                    if !connect_reply.contains(" 200 ") {
                        return;
                    }
                    let mut req = Vec::new();
                    while !req.ends_with(b"\r\n\r\n") {
                        let Ok(b) = sock.read_u8().await else { return };
                        req.push(b);
                    }
                    let _ = sock.write_all(origin_reply.as_bytes()).await;
                });
            }
        });
        addr.to_string()
    }

    #[tokio::test]
    async fn connect_probe() {
        let server = fake_proxy("HTTP/1.1 200 OK\r\n\r\n", "").await;
        let port: u16 = server.rsplit(':').next().unwrap().parse().unwrap();
        let r = connect(&cfg(&server), 2_000).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["address"], "127.0.0.1");
        assert_eq!(r["port"], port);
        assert!(r["error"].is_null());

        // Nothing listens there.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = closed.local_addr().unwrap().to_string();
        drop(closed);
        let r = connect(&cfg(&addr), 2_000).await;
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"]["code"], "PROXY_CONNECTION_REFUSED", "{r}");
        assert!(r["latency"].is_null());

        let r = connect(&cfg("ftp://h:1"), 2_000).await;
        assert_eq!(r["error"]["code"], "PROXY_INVALID", "{r}");
    }

    #[tokio::test]
    async fn http_and_exit_ip_probes_through_a_tunnel() {
        let server = fake_proxy(
            "HTTP/1.1 200 Connection established\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nc\r\n203.0.113.9\n\r\n0\r\n\r\n",
        )
        .await;
        let r = http(&cfg(&server), "http://example.test/ip", "GET", 2_000).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["status"], 200);
        assert_eq!(r["body"], "203.0.113.9\n");
        assert_eq!(r["method"], "GET");
        let r = exit_ip(&cfg(&server), "http://example.test/ip", 2_000).await;
        assert_eq!(
            r,
            json!({"ok": true, "ip": "203.0.113.9", "url": "http://example.test/ip", "error": null})
        );

        let head = http(&cfg(&server), "http://example.test/", "HEAD", 2_000).await;
        assert_eq!(head["body"], "", "{head}");
    }

    #[tokio::test]
    async fn proxy_answers_become_typed_errors() {
        let auth = fake_proxy("HTTP/1.1 407 Proxy Authentication Required\r\n\r\n", "").await;
        let r = http(&cfg(&auth), "http://example.test/", "HEAD", 2_000).await;
        assert_eq!(
            r["error"],
            json!({"code": "PROXY_AUTH_FAILED", "message": "The proxy refused the username or password (407)"})
        );
        assert!(r["status"].is_null() && r["body"].is_null());
        let rejected = fake_proxy("HTTP/1.1 403 Forbidden\r\n\r\n", "").await;
        let r = exit_ip(&cfg(&rejected), "http://example.test/", 2_000).await;
        assert_eq!(
            r["error"],
            json!({"code": "PROXY_REJECTED", "message": "The proxy refused to connect to the target (403)"})
        );
    }

    #[tokio::test]
    async fn silent_proxy_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
        let r = http(&cfg(&addr), "http://example.test/", "HEAD", 300).await;
        assert_eq!(
            r["error"],
            json!({"code": "PROXY_TIMEOUT", "message": "No answer in 300 ms"})
        );
    }

    /// A WebSocket echo server behind a fake CONNECT proxy.
    async fn ws_proxy(close_after: Option<Duration>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            while !buf.ends_with(b"\r\n\r\n") {
                buf.push(sock.read_u8().await.unwrap());
            }
            sock.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            let deadline = close_after.map(|d| tokio::time::Instant::now() + d);
            loop {
                let next = async {
                    match deadline {
                        Some(d) => tokio::time::timeout_at(d, ws.next()).await.ok(),
                        None => Some(ws.next().await),
                    }
                };
                match next.await {
                    None => {
                        let _ = ws.close(None).await;
                        return;
                    }
                    Some(Some(Ok(m))) if m.is_text() => {
                        let _ = ws.send(m).await;
                    }
                    Some(Some(Ok(_))) => {}
                    Some(_) => return,
                }
            }
        });
        addr.to_string()
    }

    #[tokio::test]
    async fn websocket_probe_holds_and_counts() {
        let server = ws_proxy(None).await;
        let probe = WsProbe {
            url: "ws://echo.test/".into(),
            timeout: 2_000,
            duration: 1_000,
            ping_interval: 300,
        };
        let r = websocket(&cfg(&server), &probe).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["sent"], 3);
        assert_eq!(r["received"], 3);
        assert!(r["duration"].as_u64().unwrap() >= 1_000);
    }

    #[tokio::test]
    async fn websocket_probe_reports_a_drop() {
        let server = ws_proxy(Some(Duration::from_millis(300))).await;
        let probe = WsProbe {
            url: "ws://echo.test/".into(),
            timeout: 2_000,
            duration: 5_000,
            ping_interval: 0,
        };
        let r = websocket(&cfg(&server), &probe).await;
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(r["error"]["code"], "PROXY_DISCONNECTED");
        let alive = r["duration"].as_u64().unwrap();
        assert!((250..2_000).contains(&alive), "{alive}");
        assert_eq!(r["sent"], 0);
    }
}
