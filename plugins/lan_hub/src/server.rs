use crate::mobile_ui::MOBILE_WEB_HTML;
use crate::models::{
    format_size, AuthMode, MessageKind, OnlinePeerInfo, PersistedAttachment, QuickShare,
};
use crate::network;
use crate::state::{guess_mime, HubState, RunningServerHandle};
use crate::tls;
use crate::zip_stream::{collect_dir_files, stream_zip_response};
use axum::body::Body;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path as AxumPath, Query, State};
use axum::http::header::HeaderValue;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use bytes::Bytes;
use chrono::Local;
use futures_util::{SinkExt, StreamExt};
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::SeekFrom;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener as StdTcpListener};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Runtime;
use tokio::sync::{oneshot, watch};
use tower::ServiceExt;

#[derive(Clone, Copy, Debug)]
struct IsTls(bool);

const MAX_MULTIPART_BYTES: usize = 2 * 1024 * 1024 * 1024; // 2 GB

pub fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .thread_name("lan-hub-net")
            .build()
            .expect("failed to build lan_hub tokio runtime")
    })
}

pub fn collect_san_ips(hub: &HubState) -> Vec<String> {
    let mut ips: Vec<String> = network::list_network_interfaces()
        .into_iter()
        .map(|i| i.ip)
        .collect();
    let preferred = hub.config().preferred_lan_ip;
    if !preferred.trim().is_empty() && !ips.iter().any(|ip| ip == preferred.trim()) {
        ips.push(preferred.trim().to_string());
    }
    ips
}

pub fn start_server(hub: &Arc<HubState>) -> Result<u16, String> {
    if hub.is_running() {
        return Ok(hub.running_port());
    }
    let cfg = hub.config();
    let tls_acceptor = if cfg.https_enabled {
        let ips = collect_san_ips(hub);
        match tls::ensure_tls_bundle(&cfg, &ips, false) {
            Ok(bundle) => {
                hub.set_tls_bundle(Some(&bundle), None);
                Some(bundle.acceptor)
            }
            Err(err) => {
                hub.set_tls_bundle(None, Some(err.clone()));
                return Err(err);
            }
        }
    } else {
        hub.set_tls_bundle(None, None);
        None
    };

    let port = cfg.port;
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let std_listener = StdTcpListener::bind(bind_addr)
        .map_err(|e| format!("无法绑定端口 {port}（可能已被其他程序占用）: {e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置非阻塞监听失败: {e}"))?;
    let actual_port = std_listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(port);

    let listener = {
        let _enter = runtime().enter();
        TcpListener::from_std(std_listener)
            .map_err(|e| format!("初始化异步监听失败: {e}"))?
    };

    let stop = Arc::new(AtomicBool::new(false));
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (done_tx, done_rx) = oneshot::channel();

    {
        let mut slot = hub
            .server_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = Some(RunningServerHandle {
            port: actual_port,
            stop: stop.clone(),
            shutdown_tx,
            done_rx: Some(done_rx),
        });
    }

    let router = build_router(hub.clone());
    let stop_flag = stop.clone();

    runtime().spawn(async move {
        let mut loop_shutdown = shutdown_rx.clone();
        loop {
            tokio::select! {
                _ = loop_shutdown.wait_for(|v| *v) => break,
                accept_res = listener.accept() => {
                    let (stream, peer_addr) = match accept_res {
                        Ok(pair) => pair,
                        Err(_) => continue,
                    };
                    let _ = stream.set_nodelay(true);
                    let router = router.clone();
                    let acceptor = tls_acceptor.clone();
                    let mut conn_shutdown = shutdown_rx.clone();
                    tokio::spawn(async move {
                        let serve_fut = async move {
                            let mut first = [0u8; 1];
                            let peek_res = tokio::time::timeout(
                                Duration::from_secs(5),
                                stream.peek(&mut first),
                            )
                            .await;
                            let is_tls_hello = matches!(peek_res, Ok(Ok(1)) if first[0] == 0x16);
                            if is_tls_hello {
                                if let Some(acc) = acceptor {
                                    if let Ok(Ok(tls_stream)) = tokio::time::timeout(
                                        Duration::from_secs(10),
                                        acc.accept(stream),
                                    )
                                    .await
                                    {
                                        serve_http1(tls_stream, peer_addr, true, router).await;
                                    }
                                }
                            } else {
                                serve_http1(stream, peer_addr, false, router).await;
                            }
                        };
                        tokio::select! {
                            _ = conn_shutdown.wait_for(|v| *v) => {}
                            _ = serve_fut => {}
                        }
                    });
                }
            }
        }
        stop_flag.store(true, Ordering::Relaxed);
        let _ = done_tx.send(());
    });

    Ok(actual_port)
}

async fn serve_http1<I>(io: I, peer_addr: SocketAddr, is_tls: bool, router: Router)
where
    I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = TowerToHyperService::new(tower::service_fn(
        move |req: hyper::Request<hyper::body::Incoming>| {
            let router = router.clone();
            async move {
                let mut axum_req = req.map(Body::new);
                axum_req.extensions_mut().insert(ConnectInfo(peer_addr));
                axum_req.extensions_mut().insert(IsTls(is_tls));
                router.oneshot(axum_req).await
            }
        },
    ));
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(io), service)
        .with_upgrades()
        .await;
}

pub fn stop_server(hub: &Arc<HubState>) {
    let taken = {
        let mut slot = hub
            .server_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        slot.take()
    };
    if let Some(mut handle) = taken {
        handle.stop.store(true, Ordering::Relaxed);
        hub.broadcast_ws("server_stopping", json!({}));
        let _ = handle.shutdown_tx.send(true);
        if let Some(mut rx) = handle.done_rx.take() {
            for _ in 0..80 {
                if rx.try_recv().is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    hub.clear_online_peers();
}

pub fn build_router(hub: Arc<HubState>) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route("/ca.crt", get(ca_cert_download_handler))
        .route("/cert", get(cert_guide_handler))
        .route("/ws", get(ws_handler))
        .route("/api/auth", get(auth_status_handler).post(auth_verify_handler))
        .route("/api/logout", post(logout_handler))
        .route("/api/info", get(info_handler))
        .route("/api/rooms", get(rooms_list_handler).post(rooms_create_handler))
        .route("/api/rooms/{room_id}/members", get(room_members_handler))
        .route(
            "/api/rooms/{room_id}/messages",
            get(messages_list_handler).post(messages_send_text_handler),
        )
        .route(
            "/api/rooms/{room_id}/upload",
            post(messages_upload_handler),
        )
        .route(
            "/api/attachments/{att_id}",
            get(attachment_download_handler).head(attachment_download_handler),
        )
        .route("/api/mounts", get(mounts_list_handler))
        .route("/api/mounts/{mount_id}/files", get(mount_files_handler))
        .route(
            "/api/mounts/{mount_id}/content",
            get(mount_content_handler).head(mount_content_handler),
        )
        .route("/api/mounts/{mount_id}/upload", post(mount_upload_handler))
        .route("/api/mounts/{mount_id}/zip", get(mount_zip_handler))
        .route("/s/{code}", any(quick_share_root_handler))
        .route("/s/{code}/", any(quick_share_root_handler))
        .route("/s/{code}/{*subpath}", any(quick_share_subpath_handler))
        .layer(DefaultBodyLimit::max(MAX_MULTIPART_BYTES))
        .layer(axum::middleware::from_fn_with_state(
            hub.clone(),
            cors_and_tls_middleware,
        ))
        .with_state(hub)
}

async fn cors_and_tls_middleware(
    State(hub): State<Arc<HubState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_tls = req.extensions().get::<IsTls>().is_some_and(|v| v.0);
    let peer_is_loopback = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ci| normalize_ip(ci.0.ip()).is_loopback());
    let path = req.uri().path();
    if !is_tls
        && !peer_is_loopback
        && hub.config().https_enabled
        && hub.tls_is_active()
        && path != "/ca.crt"
        && path != "/cert"
    {
        if let Some(host) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()) {
            let pq = req
                .uri()
                .path_and_query()
                .map(|v| v.as_str())
                .unwrap_or("/");
            let target = format!("https://{host}{pq}");
            if let Ok(val) = HeaderValue::from_str(&target) {
                let mut resp = StatusCode::TEMPORARY_REDIRECT.into_response();
                resp.headers_mut().insert(header::LOCATION, val);
                return resp;
            }
        }
    }

    if *req.method() == Method::OPTIONS {
        return Response::builder()
            .status(StatusCode::NO_CONTENT)
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                "GET, POST, PUT, DELETE, OPTIONS, HEAD",
            )
            .header(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "Content-Type, X-Lan-Pin, X-Lan-Token, X-Lan-Host, X-Share-Passcode, Range",
            )
            .body(Body::empty())
            .unwrap();
    }
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn ca_cert_download_handler(State(hub): State<Arc<HubState>>) -> Response {
    let rt = hub.tls_runtime();
    if rt.ca_cert_pem.trim().is_empty() {
        return (
            StatusCode::NOT_FOUND,
            "HTTPS 尚未启用或 CA 根证书尚未生成",
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/x-x509-ca-cert"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"SideWeave-LAN-Hub-CA.crt\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        rt.ca_cert_pem,
    )
        .into_response()
}

async fn cert_guide_handler(State(hub): State<Arc<HubState>>) -> Response {
    let rt = hub.tls_runtime();
    let (_, lan_url, _, _, _) = hub.compute_urls();
    let html = tls::cert_guide_html(&lan_url, &rt.fingerprint_sha256, &rt.san_ips);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
        .into_response()
}

// ---------------- Auth Helpers ----------------

#[derive(Debug, Clone)]
enum ClientIdentity {
    Host,
    QuickGuest,
    User {
        username: String,
        display_name: String,
    },
}

impl ClientIdentity {
    fn username_opt(&self) -> Option<&str> {
        match self {
            ClientIdentity::User { username, .. } => Some(username.as_str()),
            ClientIdentity::Host | ClientIdentity::QuickGuest => None,
        }
    }
}

#[derive(Deserialize, Default)]
struct AuthQuery {
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    host: Option<bool>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    room: Option<String>,
}

fn cookie_lookup(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in cookie.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k.trim() == name && !v.trim().is_empty() {
                return Some(percent_decode(v.trim()).unwrap_or_else(|| v.trim().to_string()));
            }
        }
    }
    None
}

fn extract_pin(headers: &HeaderMap, query_pin: Option<&str>) -> Option<String> {
    if let Some(p) = query_pin.filter(|v| !v.trim().is_empty()) {
        return Some(p.trim().to_string());
    }
    if let Some(p) = headers
        .get("x-lan-pin")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
    {
        return Some(p.trim().to_string());
    }
    cookie_lookup(headers, "lan_hub_pin")
}

fn extract_token(headers: &HeaderMap, query_token: Option<&str>) -> Option<String> {
    if let Some(t) = query_token.filter(|v| !v.trim().is_empty()) {
        return Some(t.trim().to_string());
    }
    if let Some(t) = headers
        .get("x-lan-token")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
    {
        return Some(t.trim().to_string());
    }
    cookie_lookup(headers, "lan_hub_token")
}

fn is_loopback_host_call(headers: &HeaderMap, host_flag: bool, peer_ip: IpAddr) -> bool {
    if !peer_ip.is_loopback() {
        return false;
    }
    host_flag
        || headers
            .get("x-lan-host")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn resolve_identity(
    hub: &HubState,
    headers: &HeaderMap,
    query_pin: Option<&str>,
    query_token: Option<&str>,
    host_flag: bool,
    peer_ip: IpAddr,
) -> Result<ClientIdentity, Response> {
    if is_loopback_host_call(headers, host_flag, peer_ip) {
        return Ok(ClientIdentity::Host);
    }

    match hub.config().auth_mode {
        AuthMode::Quick => {
            let provided = extract_pin(headers, query_pin);
            if hub.check_pin(provided.as_deref()) {
                Ok(ClientIdentity::QuickGuest)
            } else {
                Err((
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "pin_required", "message": "请输入访问码" })),
                )
                    .into_response())
            }
        }
        AuthMode::Account => {
            if let Some(tok) = extract_token(headers, query_token) {
                if let Some(sess) = hub.resolve_session(&tok) {
                    return Ok(ClientIdentity::User {
                        username: sess.username,
                        display_name: sess.display_name,
                    });
                }
            }
            Err((
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "login_required", "message": "请先使用账号密码登录" })),
            )
                .into_response())
        }
    }
}

async fn index_handler(
    State(hub): State<Arc<HubState>>,
    Query(query): Query<AuthQuery>,
) -> Response {
    let mut resp = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        MOBILE_WEB_HTML,
    )
        .into_response();
    if hub.config().auth_mode == AuthMode::Quick {
        if let Some(pin) = query.pin.as_deref() {
            if hub.check_pin(Some(pin)) && !pin.trim().is_empty() {
                let cookie = format!(
                    "lan_hub_pin={}; Path=/; Max-Age=86400; SameSite=Lax",
                    crate::state::url_encode_query(pin.trim())
                );
                if let Ok(v) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().append(header::SET_COOKIE, v);
                }
            }
        }
    }
    resp
}

async fn auth_status_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    let cfg = hub.config();
    let peer_ip = normalize_ip(addr.ip());
    let identity = resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        peer_ip,
    );
    let (authorized, user_json) = match identity {
        Ok(ClientIdentity::User {
            username,
            display_name,
        }) => (
            true,
            json!({ "username": username, "display_name": display_name }),
        ),
        Ok(_) => (true, Value::Null),
        Err(_) => (false, Value::Null),
    };
    Json(json!({
        "auth_mode": cfg.auth_mode,
        "pin_required": cfg.auth_mode == AuthMode::Quick && !cfg.access_pin.trim().is_empty(),
        "authorized": authorized,
        "host_name": cfg.device_name,
        "user": user_json,
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AuthVerifyBody {
    pin: String,
    username: String,
    password: String,
}

async fn auth_verify_handler(
    State(hub): State<Arc<HubState>>,
    Json(body): Json<AuthVerifyBody>,
) -> Response {
    match hub.config().auth_mode {
        AuthMode::Quick => {
            if !hub.check_pin(Some(&body.pin)) {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "ok": false, "message": "访问码不正确" })),
                )
                    .into_response();
            }
            let mut resp = Json(json!({ "ok": true })).into_response();
            if !body.pin.trim().is_empty() {
                let cookie = format!(
                    "lan_hub_pin={}; Path=/; Max-Age=86400; SameSite=Lax",
                    crate::state::url_encode_query(body.pin.trim())
                );
                if let Ok(v) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().append(header::SET_COOKIE, v);
                }
            }
            resp
        }
        AuthMode::Account => match hub.authenticate_user(&body.username, &body.password) {
            Ok((token, sess)) => {
                let cookie = format!(
                    "lan_hub_token={}; Path=/; Max-Age=86400; SameSite=Lax",
                    crate::state::url_encode_query(&token)
                );
                let mut resp = Json(json!({
                    "ok": true,
                    "token": token,
                    "user": {
                        "username": sess.username,
                        "display_name": sess.display_name,
                    }
                }))
                .into_response();
                if let Ok(v) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().append(header::SET_COOKIE, v);
                }
                resp
            }
            Err(msg) => (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "ok": false, "message": msg })),
            )
                .into_response(),
        },
    }
}

async fn logout_handler(
    State(hub): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    if let Some(tok) = extract_token(&headers, query.token.as_deref()) {
        hub.logout_session(&tok);
    }
    let mut resp = Json(json!({ "ok": true })).into_response();
    if let Ok(v) = HeaderValue::from_str("lan_hub_token=; Path=/; Max-Age=0; SameSite=Lax") {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

async fn info_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let cfg = hub.config();
    let user_opt = identity.username_opt();
    let visible_mounts = hub
        .list_mounts()
        .into_iter()
        .filter(|m| hub.can_access_mount(m, user_opt))
        .count();
    let user_json = match &identity {
        ClientIdentity::User {
            username,
            display_name,
        } => json!({ "username": username, "display_name": display_name }),
        _ => Value::Null,
    };
    let rooms = hub.list_rooms_for(user_opt);
    let active_room = query
        .room
        .as_deref()
        .filter(|id| rooms.iter().any(|r| r.id == *id))
        .or_else(|| rooms.first().map(|r| r.id.as_str()))
        .unwrap_or("default");
    Json(json!({
        "auth_mode": cfg.auth_mode,
        "host_name": cfg.device_name,
        "online_peers": hub.online_peer_count(),
        "external_online_count": hub.external_online_count(),
        "rooms": rooms,
        "room_members": hub.room_members_status(active_room),
        "mounts_count": visible_mounts,
        "user": user_json,
    }))
    .into_response()
}

async fn room_members_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(room_id): AxumPath<String>,
    Query(query): Query<AuthQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if !hub.can_access_room(&room_id, identity.username_opt()) {
        return (StatusCode::FORBIDDEN, "无权查看此频道成员").into_response();
    }
    Json(json!({ "members": hub.room_members_status(&room_id) })).into_response()
}

// ---------------- WebSocket ----------------

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    let ip = normalize_ip(addr.ip());
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        ip,
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let initial_name = match &identity {
        ClientIdentity::Host => hub.config().device_name,
        ClientIdentity::User { display_name, .. } => display_name.clone(),
        ClientIdentity::QuickGuest => query
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(32).collect())
            .unwrap_or_else(|| guess_device_name(&headers, ip)),
    };
    let initial_room = query
        .room
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();
    let peer_info = OnlinePeerInfo {
        conn_id: format!("ws_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]),
        username: identity.username_opt().map(str::to_string),
        display_name: initial_name,
        ip: ip.to_string(),
        is_host: matches!(identity, ClientIdentity::Host),
        active_room_id: initial_room,
        connected_at_label: Local::now().format("%H:%M").to_string(),
    };
    ws.on_upgrade(move |socket| handle_ws_connection(socket, hub, identity, peer_info))
}

async fn handle_ws_connection(
    socket: WebSocket,
    hub: Arc<HubState>,
    identity: ClientIdentity,
    peer_info: OnlinePeerInfo,
) {
    let conn_id = peer_info.conn_id.clone();
    hub.register_online_peer(peer_info);

    let mut rx = hub.ws_tx.subscribe();
    let (mut sender, mut receiver) = socket.split();
    let hub_clone = hub.clone();

    let mut send_task = tokio::spawn(async move {
        while let Ok(text) = rx.recv().await {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                let ev_type = parsed.get("type").and_then(Value::as_str).unwrap_or("");
                if ev_type == "server_stopping" {
                    let _ = sender.send(WsMessage::Close(None)).await;
                    break;
                }
                if ev_type == "session_revoked" {
                    let target = parsed
                        .pointer("/payload/username")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some(my_user) = identity.username_opt() {
                        if my_user.eq_ignore_ascii_case(target) {
                            let _ = sender.send(WsMessage::Text(text.into())).await;
                            let _ = sender.send(WsMessage::Close(None)).await;
                            break;
                        }
                    }
                    continue;
                }
                if matches!(ev_type, "message" | "message_deleted" | "room_cleared") {
                    if let Some(rid) = parsed.pointer("/payload/room_id").and_then(Value::as_str) {
                        if !hub_clone.can_access_room(rid, identity.username_opt()) {
                            continue;
                        }
                    }
                }
            }
            if sender.send(WsMessage::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    let hub_recv = hub.clone();
    let conn_id_recv = conn_id.clone();
    let mut recv_task = tokio::spawn(async move {
        while let Some(Ok(msg)) = receiver.next().await {
            match msg {
                WsMessage::Close(_) => break,
                WsMessage::Text(txt) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                        if v.get("type").and_then(Value::as_str) == Some("presence") {
                            let dn = v
                                .get("display_name")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let rid = v
                                .get("room_id")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            hub_recv.update_online_peer(&conn_id_recv, dn, rid);
                        }
                    }
                }
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => { recv_task.abort(); }
        _ = &mut recv_task => { send_task.abort(); }
    }

    hub.unregister_online_peer(&conn_id);
}

// ---------------- Chat Rooms & Messages ----------------

async fn rooms_list_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    Json(json!({ "rooms": hub.list_rooms_for(identity.username_opt()) })).into_response()
}

#[derive(Deserialize)]
struct CreateRoomBody {
    name: String,
}

async fn rooms_create_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
    Json(body): Json<CreateRoomBody>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let allowed = match identity {
        ClientIdentity::User { username, .. } => vec![username],
        _ => Vec::new(),
    };
    match hub.create_room(&body.name, allowed) {
        Ok(room) => Json(json!({ "room": room })).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, Json(json!({ "message": msg }))).into_response(),
    }
}

async fn messages_list_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(room_id): AxumPath<String>,
    Query(query): Query<AuthQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if !hub.can_access_room(&room_id, identity.username_opt()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "message": "无权访问此频道" })),
        )
            .into_response();
    }
    Json(json!({
        "room_id": room_id,
        "messages": hub.list_messages(&room_id),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SendTextBody {
    text: String,
    #[serde(default)]
    sender_name: String,
    #[serde(default)]
    from_host: bool,
}

async fn messages_send_text_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(room_id): AxumPath<String>,
    Query(query): Query<AuthQuery>,
    Json(body): Json<SendTextBody>,
) -> Response {
    let ip = normalize_ip(addr.ip());
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false) || body.from_host,
        ip,
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if !hub.can_access_room(&room_id, identity.username_opt()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "message": "无权向此频道发送消息" })),
        )
            .into_response();
    }
    let text = body.text.trim().to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "消息内容不能为空" })),
        )
            .into_response();
    }
    let (from_host, sender) = match identity {
        ClientIdentity::Host => (true, hub.config().device_name),
        ClientIdentity::User { display_name, .. } => (false, display_name),
        ClientIdentity::QuickGuest => {
            let from_host = body.from_host && ip.is_loopback();
            let s = if !body.sender_name.trim().is_empty() {
                body.sender_name
            } else if from_host {
                hub.config().device_name
            } else {
                guess_device_name(&headers, ip)
            };
            (from_host, s)
        }
    };
    match hub.add_message(
        &room_id,
        sender,
        ip.to_string(),
        from_host,
        MessageKind::Text,
        text,
        None,
    ) {
        Ok(msg) => Json(json!({ "message": msg })).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "message": err })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
struct UploadQuery {
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    sender_name: Option<String>,
    #[serde(default)]
    from_host: Option<bool>,
    #[serde(default)]
    host: Option<bool>,
}

async fn messages_upload_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(room_id): AxumPath<String>,
    Query(query): Query<UploadQuery>,
    mut multipart: Multipart,
) -> Response {
    let ip = normalize_ip(addr.ip());
    let host_flag = query.host.unwrap_or(false) || query.from_host.unwrap_or(false);
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        host_flag,
        ip,
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if !hub.can_access_room(&room_id, identity.username_opt()) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "message": "无权向此频道上传文件" })),
        )
            .into_response();
    }

    let locked_identity = match &identity {
        ClientIdentity::Host => Some((true, hub.config().device_name)),
        ClientIdentity::User { display_name, .. } => Some((false, display_name.clone())),
        ClientIdentity::QuickGuest => None,
    };

    let mut from_host = locked_identity
        .as_ref()
        .map(|(h, _)| *h)
        .unwrap_or(query.from_host.unwrap_or(false) && ip.is_loopback());
    let mut sender_name = locked_identity
        .as_ref()
        .map(|(_, name)| name.clone())
        .or_else(|| query.sender_name.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if from_host {
                hub.config().device_name
            } else {
                guess_device_name(&headers, ip)
            }
        });
    let mut caption = String::new();
    let receive_dir = hub.effective_receive_dir();
    let mut created_messages = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "sender_name" {
            if locked_identity.is_none() {
                if let Ok(txt) = field.text().await {
                    if !txt.trim().is_empty() {
                        sender_name = txt.trim().to_string();
                    }
                }
            }
            continue;
        }
        if field_name == "text" {
            if let Ok(txt) = field.text().await {
                caption = txt.trim().to_string();
            }
            continue;
        }
        let raw_filename = field
            .file_name()
            .map(str::to_string)
            .unwrap_or_else(|| format!("file_{}.bin", Local::now().format("%Y%m%d_%H%M%S")));
        let safe_name = sanitize_filename(&raw_filename);
        let dest_path = unique_dest_path(&receive_dir, &safe_name);
        let part_path = receive_dir.join(format!(
            ".sideweave-upload-{}.part",
            uuid::Uuid::new_v4().simple()
        ));

        let mut file = match tokio::fs::File::create(&part_path).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "message": format!("无法创建收件文件: {e}") })),
                )
                    .into_response();
            }
        };

        let mut total: u64 = 0;
        let mut write_err: Option<String> = None;
        while let Some(chunk_res) = field.chunk().await.transpose() {
            match chunk_res {
                Ok(chunk) => {
                    total += chunk.len() as u64;
                    if let Err(e) = file.write_all(&chunk).await {
                        write_err = Some(format!("写入文件失败: {e}"));
                        break;
                    }
                }
                Err(e) => {
                    write_err = Some(format!("读取上传数据流失败: {e}"));
                    break;
                }
            }
        }
        let _ = file.flush().await;
        drop(file);

        if let Some(err) = write_err {
            let _ = fs::remove_file(&part_path);
            return (StatusCode::BAD_REQUEST, Json(json!({ "message": err }))).into_response();
        }

        if let Err(e) = crate::storage::replace_file_atomic(&part_path, &dest_path) {
            let _ = fs::remove_file(&part_path);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "message": format!("保存文件失败: {e}") })),
            )
                .into_response();
        }

        let final_name = dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&safe_name)
            .to_string();
        let mime = guess_mime(&final_name).to_string();
        let is_image = mime.starts_with("image/");
        let att = PersistedAttachment {
            id: format!("att_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            filename: final_name,
            mime,
            size: total,
            size_label: format_size(total),
            is_image,
            disk_path: dest_path.to_string_lossy().into_owned(),
            managed: true,
        };
        let kind = if is_image {
            MessageKind::Image
        } else {
            MessageKind::File
        };
        if let Ok(msg) = hub.add_message(
            &room_id,
            sender_name.clone(),
            ip.to_string(),
            from_host,
            kind,
            std::mem::take(&mut caption),
            Some(att),
        ) {
            created_messages.push(msg);
        }
        let _ = &mut from_host;
    }

    if created_messages.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "未收到任何文件" })),
        )
            .into_response();
    }

    Json(json!({ "messages": created_messages })).into_response()
}

#[derive(Deserialize, Default)]
struct DownloadQuery {
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    host: Option<bool>,
    #[serde(default)]
    download: Option<String>,
}

async fn attachment_download_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(att_id): AxumPath<String>,
    Query(query): Query<DownloadQuery>,
    method: Method,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some((room_id, att)) = hub.find_attachment_with_room(&att_id) else {
        return (StatusCode::NOT_FOUND, "附件不存在").into_response();
    };
    if !hub.can_access_room(&room_id, identity.username_opt()) {
        return (StatusCode::FORBIDDEN, "无权访问此附件").into_response();
    }
    let path = Path::new(&att.disk_path);
    let Ok(meta) = fs::metadata(path) else {
        return (StatusCode::NOT_FOUND, "文件已被移除").into_response();
    };
    let force_download = query.download.as_deref() == Some("1");
    serve_file(
        path,
        &att.filename,
        meta.len(),
        !force_download && att.is_image,
        &headers,
        method == Method::HEAD,
    )
    .await
}

// ---------------- Shared Folders (Mounts) ----------------

async fn mounts_list_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let user_opt = identity.username_opt();
    let mounts: Vec<_> = hub
        .list_mounts()
        .into_iter()
        .filter_map(|m| {
            let (can_read, can_upload) = hub.effective_mount_access(&m, user_opt);
            if !can_read && !can_upload {
                return None;
            }
            Some(json!({
                "id": m.id,
                "name": m.name,
                "allow_read": can_read,
                "allow_upload": can_upload,
                "max_upload_mb": m.max_upload_mb,
            }))
        })
        .collect();
    Json(json!({ "mounts": mounts })).into_response()
}

#[derive(Deserialize, Default)]
struct FolderPathQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    host: Option<bool>,
    #[serde(default)]
    preview: Option<String>,
}

#[derive(Serialize)]
struct BreadcrumbItem {
    name: String,
    path: String,
}

#[derive(Serialize)]
struct DirEntryView {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    size_label: String,
    modified: String,
    is_image: bool,
    is_previewable: bool,
}

async fn mount_files_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(mount_id): AxumPath<String>,
    Query(query): Query<FolderPathQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(mount) = hub.get_mount(&mount_id) else {
        return (StatusCode::NOT_FOUND, "共享文件夹不存在").into_response();
    };
    let (can_read, can_upload) = hub.effective_mount_access(&mount, identity.username_opt());
    if !can_read && !can_upload {
        return (StatusCode::FORBIDDEN, "无权访问该共享文件夹").into_response();
    }
    if !can_read {
        return Json(json!({
            "mount_id": mount.id,
            "mount_name": mount.name,
            "allow_read": false,
            "allow_upload": can_upload,
            "path": "",
            "breadcrumbs": [{ "name": mount.name, "path": "" }],
            "entries": [],
        }))
        .into_response();
    }
    let Ok(root) = fs::canonicalize(&mount.root_path) else {
        return (StatusCode::NOT_FOUND, "目录已不存在").into_response();
    };
    let Some(relative) = decode_relative_path(&query.path) else {
        return (StatusCode::BAD_REQUEST, "路径无效").into_response();
    };
    let Ok((canonical_dir, meta)) = resolve_contained(&root, &relative) else {
        return (StatusCode::NOT_FOUND, "目录不存在").into_response();
    };
    if !meta.is_dir() {
        return (StatusCode::BAD_REQUEST, "目标不是目录").into_response();
    }
    let entries = read_dir_entries(&root, &canonical_dir, &relative);
    let mut breadcrumbs = vec![BreadcrumbItem {
        name: mount.name.clone(),
        path: String::new(),
    }];
    let mut acc = Vec::new();
    for comp in relative.components() {
        if let Component::Normal(part) = comp {
            let text = part.to_string_lossy().into_owned();
            acc.push(text.clone());
            breadcrumbs.push(BreadcrumbItem {
                name: text,
                path: acc.join("/"),
            });
        }
    }
    Json(json!({
        "mount_id": mount.id,
        "mount_name": mount.name,
        "allow_read": can_read,
        "allow_upload": can_upload,
        "path": relative_to_posix(&relative),
        "breadcrumbs": breadcrumbs,
        "entries": entries,
    }))
    .into_response()
}

async fn mount_content_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(mount_id): AxumPath<String>,
    Query(query): Query<FolderPathQuery>,
    method: Method,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(mount) = hub.get_mount(&mount_id) else {
        return (StatusCode::NOT_FOUND, "共享文件夹不存在").into_response();
    };
    let (can_read, _) = hub.effective_mount_access(&mount, identity.username_opt());
    if !can_read {
        return (StatusCode::FORBIDDEN, "无权读取该共享文件夹").into_response();
    }
    let Ok(root) = fs::canonicalize(&mount.root_path) else {
        return (StatusCode::NOT_FOUND, "目录不存在").into_response();
    };
    let Some(relative) = decode_relative_path(&query.path) else {
        return (StatusCode::BAD_REQUEST, "路径无效").into_response();
    };
    let Ok((canonical, meta)) = resolve_contained(&root, &relative) else {
        return (StatusCode::NOT_FOUND, "文件不存在").into_response();
    };
    if !meta.is_file() {
        return (StatusCode::NOT_FOUND, "不是文件").into_response();
    }
    let filename = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download");
    let inline = query.preview.as_deref() == Some("1") && is_safe_inline_preview(filename);
    serve_file(
        &canonical,
        filename,
        meta.len(),
        inline,
        &headers,
        method == Method::HEAD,
    )
    .await
}

async fn mount_upload_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(mount_id): AxumPath<String>,
    Query(query): Query<FolderPathQuery>,
    mut multipart: Multipart,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(mount) = hub.get_mount(&mount_id) else {
        return (StatusCode::NOT_FOUND, "共享文件夹不存在").into_response();
    };
    let (_, can_upload) = hub.effective_mount_access(&mount, identity.username_opt());
    if !can_upload {
        return (StatusCode::FORBIDDEN, "该目录未开启上传权限或当前账号仅限只读").into_response();
    }
    let Ok(root) = fs::canonicalize(&mount.root_path) else {
        return (StatusCode::NOT_FOUND, "目录不存在").into_response();
    };
    let target_dir = if query.path.trim().is_empty() {
        root.clone()
    } else {
        let Some(rel) = decode_relative_path(&query.path) else {
            return (StatusCode::BAD_REQUEST, "路径无效").into_response();
        };
        match resolve_contained(&root, &rel) {
            Ok((dir, meta)) if meta.is_dir() => dir,
            _ => return (StatusCode::NOT_FOUND, "目标子目录不存在").into_response(),
        }
    };

    let max_bytes = u64::from(mount.max_upload_mb.max(1)) * 1024 * 1024;
    let mut uploaded = Vec::new();

    while let Ok(Some(mut field)) = multipart.next_field().await {
        let Some(raw_name) = field.file_name().map(str::to_string) else {
            continue;
        };
        let safe_name = sanitize_filename(&raw_name);
        let dest = unique_dest_path(&target_dir, &safe_name);
        let part = target_dir.join(format!(
            ".sideweave-upload-{}.part",
            uuid::Uuid::new_v4().simple()
        ));
        let mut file = match tokio::fs::File::create(&part).await {
            Ok(f) => f,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "message": format!("创建文件失败: {e}") })),
                )
                    .into_response();
            }
        };
        let mut written: u64 = 0;
        let mut error_msg: Option<(StatusCode, String)> = None;
        while let Some(chunk_res) = field.chunk().await.transpose() {
            match chunk_res {
                Ok(chunk) => {
                    written += chunk.len() as u64;
                    if written > max_bytes {
                        error_msg = Some((
                            StatusCode::PAYLOAD_TOO_LARGE,
                            format!("单文件超出上限 {} MB", mount.max_upload_mb),
                        ));
                        break;
                    }
                    if let Err(e) = file.write_all(&chunk).await {
                        error_msg = Some((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("写入失败: {e}"),
                        ));
                        break;
                    }
                }
                Err(e) => {
                    error_msg = Some((StatusCode::BAD_REQUEST, format!("上传中断: {e}")));
                    break;
                }
            }
        }
        let _ = file.flush().await;
        drop(file);
        if let Some((code, msg)) = error_msg {
            let _ = fs::remove_file(&part);
            return (code, Json(json!({ "message": msg }))).into_response();
        }
        if let Err(e) = crate::storage::replace_file_atomic(&part, &dest) {
            let _ = fs::remove_file(&part);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "message": format!("保存文件失败: {e}") })),
            )
                .into_response();
        }
        uploaded.push(json!({
            "name": dest.file_name().and_then(|n| n.to_str()).unwrap_or(&safe_name),
            "size": written,
        }));
    }

    if uploaded.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "message": "未收到文件" })),
        )
            .into_response();
    }
    Json(json!({ "uploaded": uploaded })).into_response()
}

async fn mount_zip_handler(
    State(hub): State<Arc<HubState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(mount_id): AxumPath<String>,
    Query(query): Query<FolderPathQuery>,
) -> Response {
    let identity = match resolve_identity(
        &hub,
        &headers,
        query.pin.as_deref(),
        query.token.as_deref(),
        query.host.unwrap_or(false),
        normalize_ip(addr.ip()),
    ) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let Some(mount) = hub.get_mount(&mount_id) else {
        return (StatusCode::NOT_FOUND, "共享文件夹不存在").into_response();
    };
    let (can_read, _) = hub.effective_mount_access(&mount, identity.username_opt());
    if !can_read {
        return (StatusCode::FORBIDDEN, "无权打包下载").into_response();
    }
    let Ok(root) = fs::canonicalize(&mount.root_path) else {
        return (StatusCode::NOT_FOUND, "目录不存在").into_response();
    };
    let Some(relative) = decode_relative_path(&query.path) else {
        return (StatusCode::BAD_REQUEST, "路径无效").into_response();
    };
    let Ok((canonical_dir, meta)) = resolve_contained(&root, &relative) else {
        return (StatusCode::NOT_FOUND, "目录不存在").into_response();
    };
    if !meta.is_dir() {
        return (StatusCode::BAD_REQUEST, "目标不是目录").into_response();
    }
    let mut candidates = Vec::new();
    let mut total_bytes = 0u64;
    if let Err(err) = collect_dir_files(&root, &canonical_dir, "", &mut candidates, &mut total_bytes)
    {
        return err.into_response();
    }
    if candidates.is_empty() {
        return (StatusCode::BAD_REQUEST, "目录中没有可打包的文件").into_response();
    }
    let zip_name = relative
        .file_name()
        .map(|s| format!("{}.zip", sanitize_filename(&s.to_string_lossy())))
        .unwrap_or_else(|| format!("{}.zip", sanitize_filename(&mount.name)));
    stream_zip_response(candidates, &zip_name)
}

// ---------------- Quick Shares (/s/{code}) ----------------

async fn quick_share_root_handler(
    State(hub): State<Arc<HubState>>,
    AxumPath(code): AxumPath<String>,
    req: axum::extract::Request,
) -> Response {
    handle_quick_share(hub, code, String::new(), req).await
}

async fn quick_share_subpath_handler(
    State(hub): State<Arc<HubState>>,
    AxumPath((code, subpath)): AxumPath<(String, String)>,
    req: axum::extract::Request,
) -> Response {
    handle_quick_share(hub, code, subpath, req).await
}

async fn handle_quick_share(
    hub: Arc<HubState>,
    code: String,
    subpath: String,
    req: axum::extract::Request,
) -> Response {
    let Some(share) = hub.find_share_by_code(&code) else {
        return (StatusCode::NOT_FOUND, "分享链接不存在或已删除").into_response();
    };
    if !share.enabled {
        return (StatusCode::FORBIDDEN, "该分享链接已停用").into_response();
    }
    let now_ms = Local::now().timestamp_millis();
    if share.expires_at_ms.is_some_and(|exp| now_ms > exp) {
        return (StatusCode::GONE, "该分享链接已过期").into_response();
    }
    if share
        .max_downloads
        .is_some_and(|max| share.download_count >= max)
    {
        return (StatusCode::GONE, "该分享链接已达到最大下载次数").into_response();
    }

    let method = req.method().clone();
    let headers = req.headers().clone();
    let req_path = req.uri().path().to_string();

    if !share.passcode.is_empty() {
        if method == Method::POST {
            let body = axum::body::to_bytes(req.into_body(), 4096)
                .await
                .unwrap_or_default();
            let submitted = extract_form_passcode(&body);
            if submitted.trim() != share.passcode.trim() {
                return render_share_passcode_page(&share, &req_path, Some("提取码不正确"));
            }
            let cookie = format!(
                "lan_share_{}={}; Path=/s/{}; Max-Age=21600; SameSite=Lax",
                share.id,
                crate::state::url_encode_query(share.passcode.trim()),
                share.code
            );
            let mut resp = Response::builder()
                .status(StatusCode::SEE_OTHER)
                .header(header::LOCATION, req_path)
                .body(Body::empty())
                .unwrap();
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().append(header::SET_COOKIE, v);
            }
            return resp;
        }
        let header_ok = headers
            .get("x-share-passcode")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == share.passcode.trim());
        let cookie_name = format!("lan_share_{}", share.id);
        let cookie_ok = cookie_lookup(&headers, &cookie_name)
            .is_some_and(|v| v.trim() == share.passcode.trim());
        if !header_ok && !cookie_ok {
            return render_share_passcode_page(&share, &req_path, None);
        }
    }

    if method != Method::GET && method != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }

    let Ok(canonical_root) = fs::canonicalize(&share.target_path) else {
        return (StatusCode::NOT_FOUND, "原文件或目录已不存在").into_response();
    };

    if !share.is_dir {
        let Ok(meta) = fs::metadata(&canonical_root) else {
            return (StatusCode::NOT_FOUND, "文件已不存在").into_response();
        };
        if method == Method::GET && should_count_download(&headers) {
            if let Err((code, msg)) = hub.increment_share_download(&share.id) {
                return (
                    StatusCode::from_u16(code).unwrap_or(StatusCode::GONE),
                    msg,
                )
                    .into_response();
            }
        }
        let fname = canonical_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&share.name);
        return serve_file(
            &canonical_root,
            fname,
            meta.len(),
            false,
            &headers,
            method == Method::HEAD,
        )
        .await;
    }

    let Some(relative) = decode_relative_path(&subpath) else {
        return (StatusCode::BAD_REQUEST, "路径无效").into_response();
    };
    let Ok((canonical_target, target_meta)) = resolve_contained(&canonical_root, &relative) else {
        return (StatusCode::NOT_FOUND, "文件或目录不存在").into_response();
    };

    if target_meta.is_dir() {
        let entries = read_dir_entries(&canonical_root, &canonical_target, &relative);
        return render_share_dir_page(&share, &req_path, &entries);
    }

    if method == Method::GET && should_count_download(&headers) {
        if let Err((code, msg)) = hub.increment_share_download(&share.id) {
            return (
                StatusCode::from_u16(code).unwrap_or(StatusCode::GONE),
                msg,
            )
                .into_response();
        }
    }
    let fname = canonical_target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    serve_file(
        &canonical_target,
        fname,
        target_meta.len(),
        false,
        &headers,
        method == Method::HEAD,
    )
    .await
}

// ---------------- File Serving & Helpers ----------------

async fn serve_file(
    canonical: &Path,
    filename: &str,
    file_len: u64,
    inline: bool,
    headers: &HeaderMap,
    head_only: bool,
) -> Response {
    let mut file = match tokio::fs::File::open(canonical).await {
        Ok(f) => f,
        Err(_) => return (StatusCode::NOT_FOUND, "无法打开文件").into_response(),
    };
    let mime = if inline {
        guess_mime(filename)
    } else {
        "application/octet-stream"
    };

    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| parse_byte_range(r, file_len));

    let (status, content_len, content_range) = match range {
        Some((start, end)) => {
            if file.seek(SeekFrom::Start(start)).await.is_err() {
                return (StatusCode::INTERNAL_SERVER_ERROR, "无法定位文件").into_response();
            }
            (
                StatusCode::PARTIAL_CONTENT,
                end - start + 1,
                Some(format!("bytes {start}-{end}/{file_len}")),
            )
        }
        None => (StatusCode::OK, file_len, None),
    };

    let disposition_type = if inline { "inline" } else { "attachment" };
    let encoded_name = crate::state::url_encode_query(filename);
    let ascii_name: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let disposition = format!(
        "{disposition_type}; filename=\"{}\"; filename*=UTF-8''{}",
        if ascii_name.trim_matches('_').is_empty() {
            "download"
        } else {
            &ascii_name
        },
        encoded_name
    );

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_DISPOSITION, disposition)
        .header(header::CACHE_CONTROL, "no-store");

    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }

    if head_only {
        return builder.body(Body::empty()).unwrap();
    }

    let stream = futures_util::stream::unfold((file, content_len), |(mut f, remaining)| async move {
        if remaining == 0 {
            return None;
        }
        let to_read = (remaining as usize).min(64 * 1024);
        let mut buf = vec![0u8; to_read];
        match f.read(&mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                    (f, remaining - n as u64),
                ))
            }
        }
    });

    builder.body(Body::from_stream(stream)).unwrap()
}

fn parse_byte_range(header_val: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let rest = header_val.trim().strip_prefix("bytes=")?;
    let first = rest.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn should_count_download(headers: &HeaderMap) -> bool {
    match headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(r) => r.trim().starts_with("bytes=0-"),
    }
}

pub fn decode_relative_path(raw: &str) -> Option<PathBuf> {
    let decoded = percent_decode(raw).unwrap_or_else(|| raw.to_string());
    let trimmed = decoded.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Some(PathBuf::new());
    }
    let mut relative = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            continue;
        }
        if seg == "."
            || seg == ".."
            || seg.contains('\\')
            || seg.contains(':')
            || seg.chars().any(char::is_control)
        {
            return None;
        }
        relative.push(seg);
    }
    Some(relative)
}

pub fn resolve_contained(root: &Path, relative: &Path) -> Result<(PathBuf, fs::Metadata), ()> {
    let target = root.join(relative);
    let canonical = fs::canonicalize(&target).map_err(|_| ())?;
    if !canonical.starts_with(root) {
        return Err(());
    }
    let meta = fs::metadata(&canonical).map_err(|_| ())?;
    Ok((canonical, meta))
}

fn read_dir_entries(root: &Path, canonical_dir: &Path, relative: &Path) -> Vec<DirEntryView> {
    let Ok(rd) = fs::read_dir(canonical_dir) else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".sideweave-upload-") && name.ends_with(".part") {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(entry.path()) else {
            continue;
        };
        if !canonical.starts_with(root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        let modified = meta
            .modified()
            .map(|t| {
                chrono::DateTime::<Local>::from(t)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|_| "—".into());
        raw.push((name, meta.is_dir(), meta.len(), modified));
    }
    raw.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });

    let rel_posix = relative_to_posix(relative);
    raw.into_iter()
        .map(|(name, is_dir, size, modified)| {
            let entry_path = if rel_posix.is_empty() {
                name.clone()
            } else {
                format!("{rel_posix}/{name}")
            };
            let mime = guess_mime(&name);
            DirEntryView {
                is_image: !is_dir && mime.starts_with("image/"),
                is_previewable: !is_dir && is_safe_inline_preview(&name),
                size_label: if is_dir {
                    "文件夹".into()
                } else {
                    format_size(size)
                },
                name,
                path: entry_path,
                is_dir,
                size,
                modified,
            }
        })
        .collect()
}

fn relative_to_posix(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn is_safe_inline_preview(filename: &str) -> bool {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "mp4"
            | "webm"
            | "mov"
            | "mp3"
            | "wav"
            | "ogg"
            | "m4a"
            | "pdf"
            | "txt"
            | "md"
            | "json"
            | "log"
    )
}

pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("file").trim();
    let cleaned: String = base
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .take(180)
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        format!("file_{}", Local::now().format("%H%M%S"))
    } else {
        trimmed.to_string()
    }
}

fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = path.extension().and_then(|e| e.to_str());
    for idx in 1..10000 {
        let name = match ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{}_{}", uuid::Uuid::new_v4().simple(), filename))
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        other => other,
    }
}

fn guess_device_name(headers: &HeaderMap, ip: IpAddr) -> String {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if ua.contains("iPhone") {
        "iPhone".into()
    } else if ua.contains("iPad") {
        "iPad".into()
    } else if ua.contains("Android") {
        "Android 手机".into()
    } else if ua.contains("Macintosh") {
        "Mac 电脑".into()
    } else if ua.contains("Windows") {
        "Windows 电脑".into()
    } else {
        format!("设备 {ip}")
    }
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn extract_form_passcode(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    for pair in text.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "passcode" {
                let plus = v.replace('+', " ");
                return percent_decode(&plus).unwrap_or(plus);
            }
        }
    }
    String::new()
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn render_share_passcode_page(share: &QuickShare, action: &str, err: Option<&str>) -> Response {
    let title = escape_html(&share.name);
    let action_esc = escape_html(action);
    let err_html = err
        .map(|m| format!("<p class=\"err\">{}</p>", escape_html(m)))
        .unwrap_or_default();
    let html = format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>提取文件 · {title}</title>
<style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#0f172a;color:#e2e8f0;font-family:system-ui,-apple-system,sans-serif;padding:16px}}.card{{width:min(380px,100%);background:#1e293b;border:1px solid #334155;border-radius:14px;padding:24px;box-sizing:border-box}}h1{{margin:0 0 8px;font-size:18px}}p{{margin:0 0 14px;font-size:13px;color:#94a3b8}}.err{{color:#f87171;background:rgba(248,113,113,.12);padding:8px 10px;border-radius:8px}}input{{width:100%;box-sizing:border-box;padding:10px 12px;border-radius:8px;border:1px solid #475569;background:#0f172a;color:#f8fafc;font-size:15px;margin-bottom:12px}}button{{width:100%;padding:10px;border:0;border-radius:8px;background:#3b82f6;color:#fff;font-weight:600;font-size:14px;cursor:pointer}}</style></head>
<body><form class="card" method="post" action="{action_esc}"><h1>{title}</h1><p>此分享链接受提取码保护，请输入提取码继续。</p>{err_html}<input type="password" name="passcode" placeholder="输入提取码" autofocus required /><button type="submit">验证并提取</button></form></body></html>"#
    );
    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

fn render_share_dir_page(share: &QuickShare, current_path: &str, entries: &[DirEntryView]) -> Response {
    let title = escape_html(&share.name);
    let base = current_path.trim_end_matches('/');
    let mut rows = String::new();
    for entry in entries {
        let seg = crate::state::url_encode_query(&entry.name);
        let href = format!("{base}/{seg}{}", if entry.is_dir { "/" } else { "" });
        let icon = if entry.is_dir { "📁" } else { "📄" };
        rows.push_str(&format!(
            "<tr><td><a href=\"{href}\">{icon} {}</a></td><td class=\"m\">{}</td><td class=\"m\">{}</td></tr>",
            escape_html(&entry.name),
            escape_html(&entry.size_label),
            escape_html(&entry.modified)
        ));
    }
    if rows.is_empty() {
        rows.push_str("<tr><td colspan=\"3\" class=\"m\">空目录</td></tr>");
    }
    let html = format!(
        r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} · 局域网分享</title>
<style>body{{margin:0;padding:16px;background:#0f172a;color:#e2e8f0;font-family:system-ui,-apple-system,sans-serif}}.wrap{{max-width:760px;margin:0 auto;background:#1e293b;border:1px solid #334155;border-radius:12px;overflow:hidden}}h1{{margin:0;padding:14px 18px;font-size:16px;border-bottom:1px solid #334155}}table{{width:100%;border-collapse:collapse;font-size:13.5px}}td{{padding:10px 16px;border-bottom:1px solid #0f172a}}a{{color:#60a5fa;text-decoration:none;word-break:break-all}}.m{{color:#94a3b8;font-size:12px;white-space:nowrap}}</style></head>
<body><div class="wrap"><h1>📁 {title}</h1><table>{rows}</table></div></body></html>"#
    );
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}
