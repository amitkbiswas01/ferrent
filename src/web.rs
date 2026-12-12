//! Local control API and web UI.
//!
//! Listens on 127.0.0.1 (the CLI and the single-instance check use it). With
//! "remote access" enabled and a password set, it listens on all interfaces.
//!
//! Protections:
//! - Without a password, only programs of the same user on this computer may
//!   connect (checked through /proc, see [`crate::localuser`]).
//! - With a password, every request needs HTTP basic auth. Repeated wrong
//!   passwords from one address are throttled.
//! - Every POST must carry the `X-Requested-By` header. Browsers do not let other
//!   websites send custom headers cross-origin without a CORS preflight, which we
//!   never approve, so a malicious page cannot drive the API (CSRF).
//! - When only listening locally, the `Host` header must be a loopback name, which
//!   blocks DNS-rebinding attacks.
//! - Responses carry a strict Content-Security-Policy and may not be framed.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::IncomingStream;
use axum::{Json, Router};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;
use tracing::{info, warn};

use crate::engine::{AddOptions, Engine, QueueMove, RatioMode, Source};
use crate::localuser;
use crate::settings::APP_NAME;

pub const CSRF_HEADER: &str = "x-requested-by";

const INDEX_HTML: &str = include_str!("../assets/web/index.html");
const APP_JS: &str = include_str!("../assets/web/app.js");
const STYLE_CSS: &str = include_str!("../assets/web/style.css");
const ICON_SVG: &str = include_str!("../assets/icon.svg");

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; \
    base-uri 'none'; form-action 'self'";

/// Wrong passwords allowed from one address before it has to wait.
const MAX_AUTH_FAILURES: u32 = 5;
const AUTH_LOCKOUT: Duration = Duration::from_secs(60);

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}

fn bad_request(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

type ApiResult<T> = Result<T, ApiError>;

/// Both ends of a connection; used to look up who owns the client socket.
#[derive(Clone, Copy, Debug)]
struct Conn {
    local: Option<SocketAddr>,
    peer: SocketAddr,
}

impl Connected<IncomingStream<'_, TcpListener>> for Conn {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Conn {
            local: stream.io().local_addr().ok(),
            peer: *stream.remote_addr(),
        }
    }
}

struct Guard {
    engine: Arc<Engine>,
    /// Listening on all interfaces (remote access on and a password set).
    remote: bool,
    throttle: Throttle,
}

/// Counts wrong passwords per address.
#[derive(Default)]
struct Throttle(Mutex<HashMap<IpAddr, (u32, Instant)>>);

/// Bind and serve. Returns an error if the port is taken.
pub async fn serve(engine: Arc<Engine>) -> anyhow::Result<()> {
    let s = engine.settings();
    let remote = s.rpc_remote_access && !s.rpc_password.is_empty();
    if s.rpc_remote_access && !remote {
        engine.push_message(
            "Remote access is off because no password is set. \
             Set one in Preferences → Remote, then restart.",
        );
    }
    let ip = if remote {
        std::net::IpAddr::from(std::net::Ipv6Addr::UNSPECIFIED)
    } else {
        Ipv4Addr::LOCALHOST.into()
    };
    let listener = TcpListener::bind(SocketAddr::new(ip, s.rpc_port)).await?;
    if !remote && !localuser::available() {
        warn!("cannot check which user connects to the web UI on this system");
    }
    info!("web UI on http://{}", listener.local_addr()?);
    let app = router(engine.clone()).layer(middleware::from_fn_with_state(
        Arc::new(Guard {
            engine,
            remote,
            throttle: Throttle::default(),
        }),
        guard,
    ));
    axum::serve(listener, app.into_make_service_with_connect_info::<Conn>()).await?;
    Ok(())
}

fn router(engine: Arc<Engine>) -> Router {
    Router::new()
        .route(
            "/",
            get(|| async { asset("text/html; charset=utf-8", INDEX_HTML) }),
        )
        .route(
            "/app.js",
            get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }),
        )
        .route(
            "/style.css",
            get(|| async { asset("text/css; charset=utf-8", STYLE_CSS) }),
        )
        .route(
            "/icon.svg",
            get(|| async { asset("image/svg+xml", ICON_SVG) }),
        )
        .route("/api/session", get(session_info))
        .route("/api/torrents", get(list))
        .route("/api/torrents/{id}", get(details))
        .route("/api/torrents/add", post(add))
        .route("/api/torrents/upload", post(upload))
        .route("/api/torrents/action", post(action))
        .route("/api/torrents/{id}/files", post(set_files))
        .route("/api/torrents/{id}/ratio", post(set_ratio))
        .route("/api/alt-speed", post(alt_speed))
        .route("/api/focus", post(focus))
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .with_state(engine)
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

async fn guard(State(g): State<Arc<Guard>>, req: Request, next: Next) -> Response {
    let mut resp = match check(&g, &req) {
        Ok(()) => next.run(req).await,
        Err(resp) => resp,
    };
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn check(g: &Guard, req: &Request) -> Result<(), Response> {
    let s = g.engine.settings();
    let headers = req.headers();
    let conn = req.extensions().get::<ConnectInfo<Conn>>().map(|c| c.0);
    let deny = |status: StatusCode, msg: &'static str| Err((status, msg).into_response());

    if !g.remote && !host_is_loopback(headers) {
        return deny(StatusCode::FORBIDDEN, "host not allowed");
    }

    if s.rpc_password.is_empty() {
        // No password: only this user's own programs on this computer.
        let Some(conn) = conn else {
            return deny(StatusCode::FORBIDDEN, "unknown client");
        };
        if !is_loopback(conn.peer.ip()) {
            return deny(StatusCode::FORBIDDEN, "remote access needs a password");
        }
        if !same_user(conn) {
            return deny(
                StatusCode::FORBIDDEN,
                "connection from another user's program",
            );
        }
    } else {
        let ip = conn.map(|c| c.peer.ip());
        if ip.is_some_and(|ip| g.throttle.locked_out(ip)) {
            return deny(
                StatusCode::TOO_MANY_REQUESTS,
                "too many wrong passwords; wait a minute",
            );
        }
        match auth_check(headers, &s.rpc_username, &s.rpc_password) {
            Auth::Ok => {
                if let Some(ip) = ip {
                    g.throttle.clear(ip);
                }
            }
            outcome => {
                if outcome == Auth::Wrong
                    && let Some(ip) = ip
                {
                    g.throttle.record_failure(ip);
                }
                let realm = format!("Basic realm=\"{APP_NAME}\", charset=\"UTF-8\"");
                return Err(Response::builder()
                    .status(StatusCode::UNAUTHORIZED)
                    .header(header::WWW_AUTHENTICATE, realm)
                    .body(Body::from("authentication required"))
                    .unwrap());
            }
        }
    }

    if req.method() != Method::GET && !headers.contains_key(CSRF_HEADER) {
        return deny(StatusCode::FORBIDDEN, "missing X-Requested-By header");
    }
    Ok(())
}

impl Throttle {
    fn locked_out(&self, ip: IpAddr) -> bool {
        self.0
            .lock()
            .unwrap()
            .get(&ip)
            .is_some_and(|(n, last)| *n >= MAX_AUTH_FAILURES && last.elapsed() < AUTH_LOCKOUT)
    }

    fn clear(&self, ip: IpAddr) {
        self.0.lock().unwrap().remove(&ip);
    }

    fn record_failure(&self, ip: IpAddr) {
        let mut f = self.0.lock().unwrap();
        if f.len() > 4096 {
            f.retain(|_, (_, last)| last.elapsed() < AUTH_LOCKOUT);
        }
        let e = f.entry(ip).or_insert((0, Instant::now()));
        if e.1.elapsed() >= AUTH_LOCKOUT {
            e.0 = 0;
        }
        e.0 += 1;
        e.1 = Instant::now();
        warn!(%ip, "wrong web UI password");
    }
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// Does the client socket belong to the user running this program?
fn same_user(conn: Conn) -> bool {
    if !localuser::available() {
        return true; // No /proc: nothing to check against (warned at startup).
    }
    let Some(local) = conn.local else {
        return false;
    };
    match (
        localuser::connection_owner(local, conn.peer),
        localuser::my_uid(),
    ) {
        (Some(owner), Some(me)) => owner == me,
        _ => false,
    }
}

fn host_is_loopback(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return true; // HTTP/1.0 clients without Host; nothing to rebind.
    };
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1")
}

#[derive(PartialEq)]
enum Auth {
    Ok,
    /// No credentials sent (a browser's first request before it asks the user).
    Missing,
    Wrong,
}

fn auth_check(headers: &HeaderMap, user: &str, pass: &str) -> Auth {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return Auth::Missing;
    };
    let Some(token) = value.strip_prefix("Basic ") else {
        return Auth::Wrong;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(token.trim()) else {
        return Auth::Wrong;
    };
    let expected = format!("{user}:{pass}");
    if constant_time_eq(&decoded, expected.as_bytes()) {
        Auth::Ok
    } else {
        Auth::Wrong
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Accept magnet links, info hashes, http(s) URLs and absolute paths of local
/// .torrent files. Anything else (relative paths, "-" for stdin) is refused.
fn check_uri(uri: &str) -> ApiResult<()> {
    let lower = uri.to_ascii_lowercase();
    let ok = lower.starts_with("magnet:")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || (uri.len() == 40 && uri.chars().all(|c| c.is_ascii_hexdigit()))
        || std::path::Path::new(uri.strip_prefix("file://").unwrap_or(uri)).is_absolute();
    if ok {
        Ok(())
    } else {
        Err(bad_request(format!(
            "not a magnet link, URL or absolute path to a .torrent file: {uri}"
        )))
    }
}

async fn session_info(State(e): State<Arc<Engine>>) -> impl IntoResponse {
    Json(e.session_info())
}

async fn list(State(e): State<Arc<Engine>>) -> impl IntoResponse {
    Json(e.torrents())
}

async fn details(
    State(e): State<Arc<Engine>>,
    Path(id): Path<usize>,
) -> ApiResult<impl IntoResponse> {
    Ok(Json(e.details(id)?))
}

#[derive(Deserialize)]
struct AddBody {
    uris: Vec<String>,
    #[serde(default)]
    paused: Option<bool>,
    /// Sent when the app is launched with a file or link while already running:
    /// let the GUI show its "add" dialog instead of adding directly.
    #[serde(default)]
    interactive: bool,
}

/// Add magnet links, URLs or local file paths. Returns at once; magnet links
/// appear as "fetching metadata" until resolved.
async fn add(
    State(e): State<Arc<Engine>>,
    Json(body): Json<AddBody>,
) -> ApiResult<impl IntoResponse> {
    let uris: Vec<String> = body
        .uris
        .iter()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .collect();
    if uris.is_empty() {
        return Err(bad_request("no uris given"));
    }
    for u in &uris {
        check_uri(u)?;
    }
    let uris = if body.interactive {
        match e.offer_to_gui(uris) {
            Ok(()) => return Ok(Json(json!({ "ok": true }))),
            Err(uris) => uris,
        }
    } else {
        uris
    };
    for uri in uris {
        e.add_in_background(
            Source::Uri(uri),
            AddOptions {
                paused: body.paused,
                ..Default::default()
            },
        );
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct UploadQuery {
    #[serde(default)]
    paused: Option<bool>,
}

/// Add a .torrent file sent as the raw request body.
async fn upload(
    State(e): State<Arc<Engine>>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> ApiResult<impl IntoResponse> {
    let id = e
        .add(
            Source::Bytes(body.to_vec()),
            AddOptions {
                paused: q.paused,
                ..Default::default()
            },
        )
        .await?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Ids {
    All(String),
    List(Vec<usize>),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Action {
    Start,
    StartNow,
    Stop,
    Remove,
    RemoveData,
    Verify,
    QueueTop,
    QueueUp,
    QueueDown,
    QueueBottom,
}

#[derive(Deserialize)]
struct ActionBody {
    ids: Ids,
    action: Action,
}

async fn action(
    State(e): State<Arc<Engine>>,
    Json(body): Json<ActionBody>,
) -> ApiResult<impl IntoResponse> {
    let ids: Vec<usize> = match body.ids {
        Ids::All(s) if s == "all" => e.torrents().iter().filter_map(|r| r.id).collect(),
        Ids::All(s) => return Err(bad_request(format!("bad ids: {s}"))),
        Ids::List(v) => v,
    };
    match body.action {
        Action::Start => e.start(&ids, false).await?,
        Action::StartNow => e.start(&ids, true).await?,
        Action::Stop => e.stop(&ids).await?,
        Action::Remove => e.remove(&ids, false).await?,
        Action::RemoveData => e.remove(&ids, true).await?,
        Action::Verify => {
            for id in ids {
                e.verify(id).await?;
            }
        }
        Action::QueueTop => e.move_in_queue(&ids, QueueMove::Top).await?,
        Action::QueueUp => e.move_in_queue(&ids, QueueMove::Up).await?,
        Action::QueueDown => e.move_in_queue(&ids, QueueMove::Down).await?,
        Action::QueueBottom => e.move_in_queue(&ids, QueueMove::Bottom).await?,
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct FilesBody {
    wanted: Vec<usize>,
}

async fn set_files(
    State(e): State<Arc<Engine>>,
    Path(id): Path<usize>,
    Json(body): Json<FilesBody>,
) -> ApiResult<impl IntoResponse> {
    let wanted: HashSet<usize> = body.wanted.into_iter().collect();
    e.set_wanted_files(id, &wanted).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn set_ratio(
    State(e): State<Arc<Engine>>,
    Path(id): Path<usize>,
    Json(mode): Json<RatioMode>,
) -> ApiResult<impl IntoResponse> {
    e.set_ratio_mode(id, mode)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct AltSpeedBody {
    enabled: bool,
}

async fn alt_speed(
    State(e): State<Arc<Engine>>,
    Json(body): Json<AltSpeedBody>,
) -> ApiResult<impl IntoResponse> {
    e.set_alt_speed(body.enabled)?;
    Ok(Json(json!({ "ok": true })))
}

async fn focus(State(e): State<Arc<Engine>>) -> impl IntoResponse {
    e.request_focus();
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn with_host(h: &str) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(header::HOST, HeaderValue::from_str(h).unwrap());
        m
    }

    #[test]
    fn loopback_hosts() {
        assert!(host_is_loopback(&with_host("localhost:9095")));
        assert!(host_is_loopback(&with_host("127.0.0.1:9095")));
        assert!(host_is_loopback(&with_host("[::1]:9095")));
        assert!(host_is_loopback(&with_host("localhost")));
        assert!(!host_is_loopback(&with_host("evil.example:9095")));
        assert!(!host_is_loopback(&with_host("127.0.0.1.evil.example")));
    }

    #[test]
    fn basic_auth() {
        let mut m = HeaderMap::new();
        let token = base64::engine::general_purpose::STANDARD.encode("bob:secret");
        m.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Basic {token}")).unwrap(),
        );
        assert!(auth_check(&m, "bob", "secret") == Auth::Ok);
        assert!(auth_check(&m, "bob", "wrong") == Auth::Wrong);
        assert!(auth_check(&HeaderMap::new(), "bob", "secret") == Auth::Missing);
    }

    #[test]
    fn uri_checks() {
        assert!(check_uri("magnet:?xt=urn:btih:abc").is_ok());
        assert!(check_uri("https://example.org/a.torrent").is_ok());
        assert!(check_uri("/home/me/a.torrent").is_ok());
        assert!(check_uri("file:///home/me/a.torrent").is_ok());
        assert!(check_uri("0123456789abcdef0123456789abcdef01234567").is_ok());
        assert!(check_uri("-").is_err());
        assert!(check_uri("a.torrent").is_err());
        assert!(check_uri("../a.torrent").is_err());
    }

    #[test]
    fn throttles_wrong_passwords() {
        let t = Throttle::default();
        let ip: IpAddr = "192.0.2.1".parse().unwrap();
        for _ in 0..MAX_AUTH_FAILURES - 1 {
            t.record_failure(ip);
        }
        assert!(!t.locked_out(ip));
        t.record_failure(ip);
        assert!(t.locked_out(ip));
        assert!(!t.locked_out("192.0.2.2".parse().unwrap()));
        t.clear(ip);
        assert!(!t.locked_out(ip));
    }
}
