use crate::models::{AuthMode, FolderMount, FolderPermission, QuickShare, ServerConfig};
use std::collections::BTreeMap;
use crate::network::{self, RawAdapterInfo};
use crate::server;
use crate::state::HubState;
use crate::storage;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

struct TestEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
    dir: PathBuf,
    hub: Arc<HubState>,
    port: u16,
}

impl TestEnv {
    fn new(name: &str) -> Self {
        let lock = storage::acquire_test_lock();
        let dir = std::env::temp_dir().join(format!(
            "sideweave_lan_hub_v2_test_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        storage::set_test_data_dir(Some(dir.clone()));

        let port = pick_free_port();
        let hub = Arc::new(HubState::new());
        let mut cfg = ServerConfig::default();
        cfg.port = port;
        hub.update_config(cfg).expect("save test config");
        server::start_server(&hub).expect("start test server");

        Self {
            _lock: lock,
            dir,
            hub,
            port,
        }
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        server::stop_server(&self.hub);
        storage::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn pick_free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

struct HttpResp {
    status: u16,
    _headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpResp {
    fn body_str(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("valid json response")
    }
}

async fn send_http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> HttpResp {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect server");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    if !body.is_empty() {
        stream.write_all(body).await.unwrap();
    }
    stream.flush().await.unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n").expect("http headers");
    let head = String::from_utf8_lossy(&raw[..sep]);
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut map = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let body_raw = &raw[sep + 4..];
    let body = if map
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked(body_raw)
    } else {
        body_raw.to_vec()
    };
    HttpResp {
        status,
        _headers: map,
        body,
    }
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let len_str = std::str::from_utf8(&data[..pos]).unwrap_or("0").trim();
        let len = usize::from_str_radix(len_str.split(';').next().unwrap_or("0"), 16).unwrap_or(0);
        data = &data[pos + 2..];
        if len == 0 {
            break;
        }
        let take = len.min(data.len());
        out.extend_from_slice(&data[..take]);
        data = &data[take..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

#[test]
fn nic_prioritization_prefers_physical_wifi_over_virtual_tun() {
    let raw = vec![
        RawAdapterInfo {
            name: "Clash".into(),
            description: "Wintun Userspace Tunnel".into(),
            ip: Ipv4Addr::new(198, 18, 0, 1),
            prefix_len: 16,
            has_gateway: true,
            if_type: 53,
            metric: 1,
        },
        RawAdapterInfo {
            name: "WLAN".into(),
            description: "Intel Wi-Fi 6E".into(),
            ip: Ipv4Addr::new(192, 168, 1, 88),
            prefix_len: 24,
            has_gateway: true,
            if_type: 71,
            metric: 25,
        },
    ];
    let sorted = network::sort_and_mark_interfaces(raw);
    assert_eq!(sorted[0].ip, "192.168.1.88");
    assert!(sorted[0].recommended);
}

#[tokio::test]
async fn chat_text_and_websocket_realtime_broadcast() {
    let env = TestEnv::new("chat_ws");
    let ws_url = format!("ws://127.0.0.1:{}/ws", env.port);
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("connect ws");

    let payload = serde_json::to_vec(&json!({
        "text": "hello from phone",
        "sender_name": "iPhone"
    }))
    .unwrap();
    let resp = send_http(
        env.port,
        "POST",
        "/api/rooms/default/messages",
        &[("Content-Type", "application/json")],
        &payload,
    )
    .await;
    assert_eq!(resp.status, 200);
    assert_eq!(resp.json()["message"]["text"], "hello from phone");

    // Verify WebSocket received the message event
    let mut got_msg = false;
    for _ in 0..5 {
        if let Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt))) =
            tokio::time::timeout(std::time::Duration::from_secs(2), ws_stream.next())
                .await
                .ok()
                .flatten()
        {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "message" && v["payload"]["text"] == "hello from phone" {
                got_msg = true;
                break;
            }
        }
    }
    assert!(got_msg, "websocket should receive broadcast message");
}

#[tokio::test]
async fn pin_protection_blocks_without_pin_and_allows_with_pin() {
    let env = TestEnv::new("pin_auth");
    let mut cfg = env.hub.config();
    cfg.access_pin = "8899".into();
    env.hub.update_config(cfg).unwrap();

    let denied = send_http(env.port, "GET", "/api/info", &[], &[]).await;
    assert_eq!(denied.status, 401);

    let allowed = send_http(env.port, "GET", "/api/info", &[("X-Lan-Pin", "8899")], &[]).await;
    assert_eq!(allowed.status, 200);
    assert!(allowed.json()["rooms"].as_array().is_some());
}

#[tokio::test]
async fn shared_folder_browse_download_zip_and_block_traversal() {
    let env = TestEnv::new("mounts");
    let shared_dir = env.dir.join("shared_docs");
    fs::create_dir_all(&shared_dir).unwrap();
    fs::write(shared_dir.join("notes.txt"), b"lan hub test data").unwrap();

    let mount = env
        .hub
        .upsert_mount(FolderMount {
            name: "测试资料".into(),
            root_path: shared_dir.to_string_lossy().into_owned(),
            allow_read: true,
            allow_upload: true,
            ..Default::default()
        })
        .unwrap();

    let list = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/files", mount.id),
        &[],
        &[],
    )
    .await;
    assert_eq!(list.status, 200);
    assert_eq!(list.json()["entries"][0]["name"], "notes.txt");

    let dl = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/content?path=notes.txt", mount.id),
        &[],
        &[],
    )
    .await;
    assert_eq!(dl.status, 200);
    assert_eq!(dl.body, b"lan hub test data");

    // Path traversal must be rejected
    let bad = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/content?path=../state.json", mount.id),
        &[],
        &[],
    )
    .await;
    assert_eq!(bad.status, 400);

    // ZIP stream starts with PK\x03\x04
    let zip = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/zip", mount.id),
        &[],
        &[],
    )
    .await;
    assert_eq!(zip.status, 200);
    assert!(zip.body.starts_with(b"PK\x03\x04"));
}

#[tokio::test]
async fn quick_share_with_passcode_and_download_limit() {
    let env = TestEnv::new("quick_share");
    let file_path = env.dir.join("demo.txt");
    fs::write(&file_path, b"secret payload").unwrap();

    let share = env
        .hub
        .upsert_share(QuickShare {
            name: "测试直链".into(),
            code: "abc123".into(),
            target_path: file_path.to_string_lossy().into_owned(),
            passcode: "4321".into(),
            max_downloads: Some(1),
            enabled: true,
            ..Default::default()
        })
        .unwrap();

    // Missing passcode -> 401 HTML prompt
    let no_pass = send_http(env.port, "GET", &format!("/s/{}", share.code), &[], &[]).await;
    assert_eq!(no_pass.status, 401);
    assert!(no_pass.body_str().contains("提取码"));

    // Valid passcode -> 200 download
    let ok = send_http(
        env.port,
        "GET",
        &format!("/s/{}", share.code),
        &[("X-Share-Passcode", "4321")],
        &[],
    )
    .await;
    assert_eq!(ok.status, 200);
    assert_eq!(ok.body, b"secret payload");

    // Exceeds max_downloads -> 410 Gone
    let gone = send_http(
        env.port,
        "GET",
        &format!("/s/{}", share.code),
        &[("X-Share-Passcode", "4321")],
        &[],
    )
    .await;
    assert_eq!(gone.status, 410);
}

#[tokio::test]
async fn account_mode_login_isolation_locked_sender_and_revocation() {
    let env = TestEnv::new("account_auth");
    env.hub.add_user("alice", "爱丽丝", "alice123").unwrap();
    env.hub.add_user("bob", "鲍勃", "bob123").unwrap();

    let mut cfg = env.hub.config();
    cfg.auth_mode = AuthMode::Account;
    env.hub.update_config(cfg).unwrap();

    let private_room = env
        .hub
        .create_room("机密频道", vec!["alice".into()])
        .unwrap();

    let private_dir = env.dir.join("alice_only");
    fs::create_dir_all(&private_dir).unwrap();
    fs::write(private_dir.join("secret.txt"), b"top secret").unwrap();
    let private_mount = env
        .hub
        .upsert_mount(FolderMount {
            name: "仅限爱丽丝".into(),
            root_path: private_dir.to_string_lossy().into_owned(),
            allow_read: true,
            allow_upload: false,
            allowed_users: vec!["alice".into()],
            ..Default::default()
        })
        .unwrap();

    // Unauthenticated blocked
    let unauth = send_http(env.port, "GET", "/api/info", &[], &[]).await;
    assert_eq!(unauth.status, 401);

    // Localhost host desktop bypass works
    let host_ok = send_http(env.port, "GET", "/api/info", &[("X-Lan-Host", "1")], &[]).await;
    assert_eq!(host_ok.status, 200);

    // Wrong password rejected
    let bad_login = send_http(
        env.port,
        "POST",
        "/api/auth",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&json!({ "username": "alice", "password": "wrong" })).unwrap(),
    )
    .await;
    assert_eq!(bad_login.status, 401);

    // Login alice and bob
    let alice_login = send_http(
        env.port,
        "POST",
        "/api/auth",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&json!({ "username": "alice", "password": "alice123" })).unwrap(),
    )
    .await;
    assert_eq!(alice_login.status, 200);
    let alice_token = alice_login.json()["token"].as_str().unwrap().to_string();

    let bob_login = send_http(
        env.port,
        "POST",
        "/api/auth",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&json!({ "username": "bob", "password": "bob123" })).unwrap(),
    )
    .await;
    assert_eq!(bob_login.status, 200);
    let bob_token = bob_login.json()["token"].as_str().unwrap().to_string();

    // Alice sees private room & mount and can access them
    let alice_info = send_http(
        env.port,
        "GET",
        "/api/info",
        &[("X-Lan-Token", &alice_token)],
        &[],
    )
    .await;
    assert_eq!(alice_info.status, 200);
    assert!(alice_info.json()["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == private_room.id));
    assert_eq!(alice_info.json()["mounts_count"], 1);

    let alice_mounts = send_http(
        env.port,
        "GET",
        "/api/mounts",
        &[("X-Lan-Token", &alice_token)],
        &[],
    )
    .await;
    assert_eq!(alice_mounts.status, 200);
    assert!(alice_mounts.json()["mounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == private_mount.id));

    let alice_room_ok = send_http(
        env.port,
        "GET",
        &format!("/api/rooms/{}/messages", private_room.id),
        &[("X-Lan-Token", &alice_token)],
        &[],
    )
    .await;
    assert_eq!(alice_room_ok.status, 200);

    let alice_mount_ok = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/files", private_mount.id),
        &[("X-Lan-Token", &alice_token)],
        &[],
    )
    .await;
    assert_eq!(alice_mount_ok.status, 200);

    // Bob cannot see or access private room & mount
    let bob_info = send_http(
        env.port,
        "GET",
        "/api/info",
        &[("X-Lan-Token", &bob_token)],
        &[],
    )
    .await;
    assert_eq!(bob_info.status, 200);
    assert!(!bob_info.json()["rooms"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == private_room.id));
    assert_eq!(bob_info.json()["mounts_count"], 0);

    let bob_mounts = send_http(
        env.port,
        "GET",
        "/api/mounts",
        &[("X-Lan-Token", &bob_token)],
        &[],
    )
    .await;
    assert_eq!(bob_mounts.status, 200);
    assert!(!bob_mounts.json()["mounts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == private_mount.id));

    let bob_room_denied = send_http(
        env.port,
        "GET",
        &format!("/api/rooms/{}/messages", private_room.id),
        &[("X-Lan-Token", &bob_token)],
        &[],
    )
    .await;
    assert_eq!(bob_room_denied.status, 403);

    let bob_mount_denied = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/files", private_mount.id),
        &[("X-Lan-Token", &bob_token)],
        &[],
    )
    .await;
    assert_eq!(bob_mount_denied.status, 403);

    // Bob sending message in default room gets locked display_name ("鲍勃")
    let bob_msg = send_http(
        env.port,
        "POST",
        "/api/rooms/default/messages",
        &[
            ("Content-Type", "application/json"),
            ("X-Lan-Token", &bob_token),
        ],
        &serde_json::to_vec(&json!({
            "text": "hi everyone",
            "sender_name": "伪造昵称"
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(bob_msg.status, 200);
    assert_eq!(bob_msg.json()["message"]["sender_name"], "鲍勃");

    // Revoking alice's sessions invalidates her token immediately
    env.hub.revoke_user_sessions("alice");
    let alice_after_kick = send_http(
        env.port,
        "GET",
        "/api/info",
        &[("X-Lan-Token", &alice_token)],
        &[],
    )
    .await;
    assert_eq!(alice_after_kick.status, 401);
}

#[tokio::test]
async fn single_port_https_tls_handshake_verifies_against_generated_ca() {
    let env = TestEnv::new("https_tls");
    assert!(env.hub.config().https_enabled);
    assert!(env.hub.tls_is_active());

    // 1. Download CA cert over plain HTTP on the same port
    let ca_resp = send_http(env.port, "GET", "/ca.crt", &[], &[]).await;
    assert_eq!(ca_resp.status, 200);
    let ca_pem = ca_resp.body_str();
    assert!(ca_pem.contains("BEGIN CERTIFICATE"));

    // 2. Cert installation guide page works over plain HTTP
    let guide = send_http(env.port, "GET", "/cert", &[], &[]).await;
    assert_eq!(guide.status, 200);
    assert!(guide.body_str().contains("SideWeave-LAN-Hub-CA.crt"));

    // 3. Build a real rustls client trusting ONLY our generated CA and complete TLS handshake + HTTPS API call
    let ca_ders = crate::tls::parse_pem_blocks(&ca_pem, &["CERTIFICATE"]).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    for der in ca_ders {
        roots
            .add(rustls_pki_types::CertificateDer::from(der))
            .expect("valid X.509 v3 CA cert");
    }
    let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();

    let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));
    let tcp = TcpStream::connect(("127.0.0.1", env.port)).await.unwrap();
    let server_name =
        rustls_pki_types::ServerName::IpAddress(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST).into());
    let mut tls_stream = connector
        .connect(server_name, tcp)
        .await
        .expect("TLS handshake against generated CA+leaf must succeed");

    let req = format!(
        "GET /api/info HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        env.port
    );
    tls_stream.write_all(req.as_bytes()).await.unwrap();
    tls_stream.flush().await.unwrap();

    let mut raw = Vec::new();
    tls_stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.starts_with("HTTP/1.1 200 OK"),
        "expected HTTP 200 over TLS, got: {text}"
    );
    assert!(text.contains("\"rooms\""), "expected JSON payload over TLS");
}

#[tokio::test]
async fn per_user_folder_read_vs_readwrite_and_user_access_api() {
    let env = TestEnv::new("folder_perms");
    env.hub.add_user("alice", "爱丽丝", "a123").unwrap();
    env.hub.add_user("bob", "鲍勃", "b123").unwrap();
    env.hub.add_user("charlie", "查理", "c123").unwrap();

    let mut cfg = env.hub.config();
    cfg.auth_mode = AuthMode::Account;
    env.hub.update_config(cfg).unwrap();

    let dir = env.dir.join("team_docs");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("readme.txt"), b"team doc").unwrap();

    let mut perms = BTreeMap::new();
    perms.insert("alice".into(), FolderPermission::ReadWrite);
    perms.insert("bob".into(), FolderPermission::Read);

    let mount = env
        .hub
        .upsert_mount(FolderMount {
            name: "团队资料".into(),
            root_path: dir.to_string_lossy().into_owned(),
            allow_read: true,
            allow_upload: true,
            restrict_users: true,
            user_permissions: perms,
            ..Default::default()
        })
        .unwrap();

    let login = |u: &'static str, p: &'static str| async move {
        let r = send_http(
            env.port,
            "POST",
            "/api/auth",
            &[("Content-Type", "application/json")],
            &serde_json::to_vec(&json!({ "username": u, "password": p })).unwrap(),
        )
        .await;
        assert_eq!(r.status, 200);
        r.json()["token"].as_str().unwrap().to_string()
    };

    let alice_tok = login("alice", "a123").await;
    let bob_tok = login("bob", "b123").await;
    let charlie_tok = login("charlie", "c123").await;

    // 1. /api/mounts reflects effective per-user read/upload capabilities
    let alice_mounts = send_http(env.port, "GET", "/api/mounts", &[("X-Lan-Token", &alice_tok)], &[]).await;
    assert_eq!(alice_mounts.json()["mounts"][0]["allow_read"], true);
    assert_eq!(alice_mounts.json()["mounts"][0]["allow_upload"], true);

    let bob_mounts = send_http(env.port, "GET", "/api/mounts", &[("X-Lan-Token", &bob_tok)], &[]).await;
    assert_eq!(bob_mounts.json()["mounts"][0]["allow_read"], true);
    assert_eq!(bob_mounts.json()["mounts"][0]["allow_upload"], false);

    let charlie_mounts = send_http(env.port, "GET", "/api/mounts", &[("X-Lan-Token", &charlie_tok)], &[]).await;
    assert!(charlie_mounts.json()["mounts"].as_array().unwrap().is_empty());

    // 2. Multipart upload helper
    let boundary = "----SideWeaveBoundary";
    let multipart_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"up.txt\"\r\nContent-Type: text/plain\r\n\r\nhello upload\r\n--{boundary}--\r\n"
    );
    let ct = format!("multipart/form-data; boundary={boundary}");

    // Alice (ReadWrite) can upload
    let alice_up = send_http(
        env.port,
        "POST",
        &format!("/api/mounts/{}/upload", mount.id),
        &[("Content-Type", &ct), ("X-Lan-Token", &alice_tok)],
        multipart_body.as_bytes(),
    )
    .await;
    assert_eq!(alice_up.status, 200);
    assert!(dir.join("up.txt").is_file());

    // Bob (Read only) can download but CANNOT upload (403)
    let bob_dl = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/content?path=readme.txt", mount.id),
        &[("X-Lan-Token", &bob_tok)],
        &[],
    )
    .await;
    assert_eq!(bob_dl.status, 200);

    let bob_up_denied = send_http(
        env.port,
        "POST",
        &format!("/api/mounts/{}/upload", mount.id),
        &[("Content-Type", &ct), ("X-Lan-Token", &bob_tok)],
        multipart_body.as_bytes(),
    )
    .await;
    assert_eq!(bob_up_denied.status, 403);

    // Charlie (None) cannot browse or upload (403)
    let charlie_files = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/files", mount.id),
        &[("X-Lan-Token", &charlie_tok)],
        &[],
    )
    .await;
    assert_eq!(charlie_files.status, 403);

    // 3. Upgrade Bob via set_user_access -> Bob can now upload while Alice keeps ReadWrite & Charlie stays blocked
    let mut bob_perms = BTreeMap::new();
    bob_perms.insert(mount.id.clone(), FolderPermission::ReadWrite);
    env.hub
        .set_user_access("bob", vec!["default".into()], bob_perms)
        .unwrap();

    let bob_up_ok = send_http(
        env.port,
        "POST",
        &format!("/api/mounts/{}/upload", mount.id),
        &[("Content-Type", &ct), ("X-Lan-Token", &bob_tok)],
        multipart_body.as_bytes(),
    )
    .await;
    assert_eq!(bob_up_ok.status, 200);

    let alice_still_rw = send_http(env.port, "GET", "/api/mounts", &[("X-Lan-Token", &alice_tok)], &[]).await;
    assert_eq!(alice_still_rw.json()["mounts"][0]["allow_upload"], true);

    let charlie_still_blocked = send_http(
        env.port,
        "GET",
        &format!("/api/mounts/{}/files", mount.id),
        &[("X-Lan-Token", &charlie_tok)],
        &[],
    )
    .await;
    assert_eq!(charlie_still_blocked.status, 403);
}

#[tokio::test]
async fn folder_quick_share_trailing_slash_presence_and_stop_disconnects_ws() {
    let env = TestEnv::new("share_presence_stop");
    // 1. Folder quick share with trailing slash `/s/{code}/` must return 200 (not 404)
    let shared_dir = env.dir.join("quick_dir");
    fs::create_dir_all(&shared_dir).unwrap();
    fs::write(shared_dir.join("hello.txt"), b"folder share body").unwrap();
    let dir_share = env
        .hub
        .upsert_share(QuickShare {
            name: "测试目录分享".into(),
            code: "dir999".into(),
            target_path: shared_dir.to_string_lossy().into_owned(),
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let dir_listing = send_http(env.port, "GET", &format!("/s/{}/", dir_share.code), &[], &[]).await;
    assert_eq!(dir_listing.status, 200);
    assert!(dir_listing.body_str().contains("hello.txt"));

    let sub_dl = send_http(
        env.port,
        "GET",
        &format!("/s/{}/hello.txt", dir_share.code),
        &[],
        &[],
    )
    .await;
    assert_eq!(sub_dl.status, 200);
    assert_eq!(sub_dl.body, b"folder share body");

    // 2. Pasted image bytes saved cleanly
    let png_stub = b"\x89PNG\r\n\x1a\npaste";
    let pasted = env
        .hub
        .save_uploaded_bytes("default", "clip.png", png_stub, String::new())
        .unwrap();
    assert!(pasted.attachment.as_ref().unwrap().is_image);
    assert!(pasted.attachment.as_ref().unwrap().local_exists);

    // 3. Presence tracking in Account mode + stop_server immediately terminates WS
    env.hub.add_user("alice", "爱丽丝", "pw1").unwrap();
    env.hub.add_user("bob", "鲍勃", "pw2").unwrap();
    let mut cfg = env.hub.config();
    cfg.auth_mode = AuthMode::Account;
    env.hub.update_config(cfg).unwrap();

    let alice_login = send_http(
        env.port,
        "POST",
        "/api/auth",
        &[("Content-Type", "application/json")],
        &serde_json::to_vec(&json!({ "username": "alice", "password": "pw1" })).unwrap(),
    )
    .await;
    let alice_tok = alice_login.json()["token"].as_str().unwrap().to_string();

    let ws_url = format!("ws://127.0.0.1:{}/ws?token={alice_tok}&room=default", env.port);
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .expect("alice connect ws");

    // Give WS registration a moment
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    let members_resp = send_http(
        env.port,
        "GET",
        "/api/rooms/default/members",
        &[("X-Lan-Token", &alice_tok)],
        &[],
    )
    .await;
    assert_eq!(members_resp.status, 200);
    let members = members_resp.json()["members"].as_array().unwrap().clone();
    let alice_status = members
        .iter()
        .find(|m| m["username"] == "alice")
        .expect("alice in room members");
    let bob_status = members
        .iter()
        .find(|m| m["username"] == "bob")
        .expect("bob in room members");
    assert_eq!(alice_status["online"], true);
    assert_eq!(bob_status["online"], false);

    // 4. Stopping server must immediately close alice's active WebSocket and clear online peers
    server::stop_server(&env.hub);
    assert!(!env.hub.is_running());
    assert_eq!(env.hub.external_online_count(), 0);

    let mut closed = false;
    for _ in 0..10 {
        match tokio::time::timeout(std::time::Duration::from_millis(500), ws_stream.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))))
            | Ok(None)
            | Ok(Some(Err(_))) => {
                closed = true;
                break;
            }
            Ok(Some(Ok(_))) => continue,
            Err(_) => break,
        }
    }
    assert!(closed, "active WS must be closed immediately when server stops");
}

#[test]
fn chunked_upload_and_abort_roundtrip() {
    let lock = storage::acquire_test_lock();
    let dir = std::env::temp_dir().join(format!(
        "sideweave_lan_hub_chunk_test_{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    storage::set_test_data_dir(Some(dir.clone()));

    let hub = HubState::new();
    let up_id = hub.begin_chunked_upload("default", "big_shot.png").unwrap();
    let chunk1 = vec![0x89u8; 192 * 1024];
    let chunk2 = vec![0x50u8; 100 * 1024];
    assert_eq!(hub.append_chunked_upload(&up_id, &chunk1).unwrap(), 192 * 1024);
    assert_eq!(hub.append_chunked_upload(&up_id, &chunk2).unwrap(), 292 * 1024);
    let msg = hub.finish_chunked_upload(&up_id, String::new()).unwrap();
    let att = msg.attachment.expect("attachment created");
    assert!(att.is_image);
    assert_eq!(att.size, 292 * 1024);
    assert!(att.local_exists);

    // Abort cleans up .part file
    let abort_id = hub.begin_chunked_upload("default", "cancel.bin").unwrap();
    hub.append_chunked_upload(&abort_id, b"partial").unwrap();
    hub.abort_chunked_upload(&abort_id);
    assert!(hub.finish_chunked_upload(&abort_id, String::new()).is_err());

    storage::set_test_data_dir(None);
    let _ = fs::remove_dir_all(&dir);
    drop(lock);
}

#[test]
fn state_at_rest_encrypted_with_dpapi_and_migrates_legacy_plaintext() {
    let lock = storage::acquire_test_lock();
    let dir = std::env::temp_dir().join(format!(
        "sideweave_lan_hub_dpapi_test_{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    storage::set_test_data_dir(Some(dir.clone()));

    // 1. Saving via HubState writes AES-256-GCM + DPAPI encrypted envelope (no plaintext secret on disk)
    let hub = HubState::new();
    hub.add_message(
        "default",
        "本机电脑".into(),
        "127.0.0.1".into(),
        true,
        crate::models::MessageKind::Text,
        "机密聊天内容_SECRET_98765".into(),
        None,
    )
    .unwrap();

    let raw_on_disk = fs::read_to_string(storage::data_file_path()).unwrap();
    assert!(raw_on_disk.contains("aes-256-gcm+dpapi"));
    assert!(!raw_on_disk.contains("机密聊天内容_SECRET_98765"));
    assert!(storage::state_key_file_path().is_file());

    // 2. Reloading decrypts transparently
    let reloaded = storage::load_data();
    assert!(reloaded
        .messages
        .iter()
        .any(|m| m.text == "机密聊天内容_SECRET_98765"));

    // 3. Tampering ciphertext is rejected (fails back cleanly instead of returning corrupted text)
    let mut env_json: Value = serde_json::from_str(&raw_on_disk).unwrap();
    let mut ct = env_json["ciphertext"].as_str().unwrap().to_string();
    let flipped = if ct.starts_with('A') { 'B' } else { 'A' };
    ct.replace_range(0..1, &flipped.to_string());
    env_json["ciphertext"] = json!(ct);
    fs::write(
        storage::data_file_path(),
        serde_json::to_string_pretty(&env_json).unwrap(),
    )
    .unwrap();
    let tampered = storage::load_data();
    assert!(tampered.messages.is_empty());

    // 4. Legacy plaintext state.json auto-migrates to encrypted format on load
    let mut legacy = storage::PersistedData::default();
    legacy.config.device_name = "旧版明文主机".into();
    fs::write(
        storage::data_file_path(),
        serde_json::to_string_pretty(&legacy).unwrap(),
    )
    .unwrap();
    let migrated = storage::load_data();
    assert_eq!(migrated.config.device_name, "旧版明文主机");
    let raw_after_migrate = fs::read_to_string(storage::data_file_path()).unwrap();
    assert!(raw_after_migrate.contains("aes-256-gcm+dpapi"));
    assert!(!raw_after_migrate.contains("旧版明文主机"));

    storage::set_test_data_dir(None);
    let _ = fs::remove_dir_all(&dir);
    drop(lock);
}
