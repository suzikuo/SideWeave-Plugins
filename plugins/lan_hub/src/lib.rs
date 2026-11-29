pub mod mobile_ui;
pub mod models;
pub mod network;
pub mod qr;
pub mod server;
pub mod state;
pub mod storage;
pub mod tls;
pub mod zip_stream;

use models::{
    AuthMode, ChatRoom, FolderMount, FolderPermission, MessageKind, QuickShare, ServerConfig,
};
use std::collections::BTreeMap;
use serde_json::{json, Value};
use sideweave_plugin_api::{
    permissions, ErrorCode, PluginError, PluginHoverPreview, PluginManifest, PluginRequest,
    PluginRequestKind, PluginResponse, PluginRuntime, PluginTrust, PluginUi, PluginUiKind,
    API_VERSION, MANIFEST_VERSION,
};
use sideweave_plugin_sdk::{success_response, Plugin, PluginContext};
use state::hub;
use std::net::TcpListener;
use std::path::Path;

const PLUGIN_ID: &str = "lan_hub";

sideweave_plugin_sdk::export_plugin_dylib!(LanHubPlugin);

pub struct LanHubPlugin {
    manifest: PluginManifest,
}

impl Default for LanHubPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl LanHubPlugin {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                manifest_version: MANIFEST_VERSION,
                api_version: API_VERSION,
                id: sideweave_plugin_api::PluginId::new(PLUGIN_ID).expect("static plugin id"),
                name: "局域网互传台".into(),
                icon: "ui/icon.svg".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description:
                    "轻量原生局域网互传台：跨设备对话流收发文字/图片/文件、局域网共享文件夹、单文件直链扫码快传，免装证书开箱即用。".into(),
                author: "SideWeave".into(),
                runtime: PluginRuntime::DynamicLibrary,
                backend: Some("plugin.dll".into()),
                trust: PluginTrust::TrustedLocal,
                permissions: vec![
                    permissions::STORAGE.into(),
                    permissions::FILESYSTEM_READ.into(),
                    permissions::FILESYSTEM_WRITE.into(),
                    permissions::SYSTEM_FILE_PICKER.into(),
                    permissions::SYSTEM_OPEN_EXTERNAL.into(),
                    permissions::CLIPBOARD.into(),
                    permissions::NETWORK_LISTEN.into(),
                    permissions::EVENT_PUBLISH.into(),
                    permissions::NOTIFICATION_DESKTOP.into(),
                ],
                ui: Some(PluginUi {
                    entry: "ui/index.html".into(),
                    kind: Some(PluginUiKind::Vue),
                    asset_root: "ui".into(),
                    initial_width: Some(960),
                    initial_height: Some(740),
                    ..Default::default()
                }),
                hover_preview: Some(PluginHoverPreview {
                    width: Some(300),
                    height: Some(200),
                    data_method: Some("get_preview".into()),
                    entry: None,
                }),
                auto_start: false,
                minimum_host_version: None,
            },
        }
    }

    fn call(&self, request: &PluginRequest, context: &PluginContext) -> Result<Value, String> {
        let h = hub();
        h.notifier.set_services(Some(context.services_arc()));

        match request.method.as_deref() {
            Some("get_preview") => handle_get_preview(),
            Some("get_snapshot") => {
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                let auto_start = request
                    .payload
                    .get("auto_start")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if auto_start && !h.is_running() && h.config().auto_start_on_open {
                    let _ = server::start_server(h);
                }
                to_json(h.snapshot(room_id))
            }
            Some("start_server") => {
                server::start_server(h)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("stop_server") => {
                server::stop_server(h);
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("suggest_port") => Ok(json!(suggest_free_port()?)),
            Some("refresh_interfaces") => to_json(network::list_network_interfaces()),
            Some("save_config") => {
                let raw = request
                    .payload
                    .get("config")
                    .ok_or_else(|| "缺少 config 字段".to_string())?;
                let next: ServerConfig =
                    serde_json::from_value(raw.clone()).map_err(|e| format!("配置格式无效: {e}"))?;
                let old_cfg = h.config();
                let was_running = h.is_running();
                let saved = h.update_config(next)?;
                let need_restart = saved.port != old_cfg.port
                    || saved.https_enabled != old_cfg.https_enabled
                    || saved.tls_cert_path != old_cfg.tls_cert_path
                    || saved.tls_key_path != old_cfg.tls_key_path
                    || saved.preferred_lan_ip != old_cfg.preferred_lan_ip;
                if was_running && need_restart {
                    server::stop_server(h);
                    server::start_server(h)?;
                }
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("regenerate_tls_cert") => {
                let cfg = h.config();
                let ips = server::collect_san_ips(h);
                let bundle = tls::ensure_tls_bundle(&cfg, &ips, true)?;
                h.set_tls_bundle(Some(&bundle), None);
                if h.is_running() {
                    server::stop_server(h);
                    server::start_server(h)?;
                }
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("trust_windows_ca") => {
                let mut rt = h.tls_runtime();
                if rt.ca_cert_pem.trim().is_empty() {
                    let cfg = h.config();
                    let ips = server::collect_san_ips(h);
                    let bundle = tls::ensure_tls_bundle(&cfg, &ips, false)?;
                    h.set_tls_bundle(Some(&bundle), None);
                    rt = h.tls_runtime();
                }
                let msg = tls::trust_windows_ca(&rt.ca_cert_path)?;
                Ok(json!({ "message": msg }))
            }
            Some("open_tls_dir") => {
                let dir = storage::tls_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_folder(&dir)?;
                Ok(Value::Null)
            }
            Some("pick_pem_file") => {
                let title = request
                    .payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("选择 PEM 证书或私钥文件");
                Ok(json!(pick_single_file(title)?))
            }
            Some("create_room") => {
                let name = string_field(&request.payload, "name")?;
                let allowed_users = parse_string_vec(request.payload.get("allowed_users"));
                let restrict_users = request
                    .payload
                    .get("restrict_users")
                    .and_then(Value::as_bool)
                    .unwrap_or(!allowed_users.is_empty());
                let room = h.create_room_with_restriction(&name, restrict_users, allowed_users)?;
                Ok(json!({ "room": room, "snapshot": h.snapshot(Some(&room.id)) }))
            }
            Some("update_room") => {
                let id = string_field(&request.payload, "id")?;
                let name = string_field(&request.payload, "name")?;
                let allowed_users = parse_string_vec(request.payload.get("allowed_users"));
                let restrict_users = request
                    .payload
                    .get("restrict_users")
                    .and_then(Value::as_bool)
                    .unwrap_or(!allowed_users.is_empty());
                h.update_room(&id, &name, restrict_users, allowed_users)?;
                to_json(h.snapshot(Some(&id)))
            }
            Some("delete_room") => {
                let id = string_field(&request.payload, "id")?;
                h.delete_room(&id)?;
                to_json(h.snapshot(Some(ChatRoom::DEFAULT_ID)))
            }
            Some("set_auth_mode") => {
                let mode_str = string_field(&request.payload, "mode")?;
                let mut cfg = h.config();
                cfg.auth_mode = match mode_str.as_str() {
                    "account" => AuthMode::Account,
                    "quick" => AuthMode::Quick,
                    _ => return Err("无效的认证模式（仅支持 quick / account）".into()),
                };
                h.update_config(cfg)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("add_user") => {
                let username = string_field(&request.payload, "username")?;
                let password = string_field(&request.payload, "password")?;
                let display_name = request
                    .payload
                    .get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                h.add_user(&username, display_name, &password)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("update_user") => {
                let username = string_field(&request.payload, "username")?;
                let display_name = request.payload.get("display_name").and_then(Value::as_str);
                let enabled = request.payload.get("enabled").and_then(Value::as_bool);
                let new_password = request.payload.get("new_password").and_then(Value::as_str);
                h.update_user(&username, display_name, enabled, new_password)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("delete_user") => {
                let username = string_field(&request.payload, "username")?;
                h.delete_user(&username)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("kick_user") => {
                let username = string_field(&request.payload, "username")?;
                h.revoke_user_sessions(&username);
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("set_user_access") => {
                let username = string_field(&request.payload, "username")?;
                let room_ids = parse_string_vec(request.payload.get("room_ids"));
                let folder_perms: BTreeMap<String, FolderPermission> = request
                    .payload
                    .get("folder_perms")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|e| format!("文件夹权限格式无效: {e}"))?
                    .unwrap_or_default();
                h.set_user_access(&username, room_ids, folder_perms)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("send_text") => {
                if !h.is_running() {
                    return Err("服务已停止，请先启动局域网服务后再发送消息".into());
                }
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let text = string_field(&request.payload, "text")?;
                if text.trim().is_empty() {
                    return Err("消息内容不能为空".into());
                }
                let msg = h.add_message(
                    room_id,
                    h.config().device_name,
                    "127.0.0.1".into(),
                    true,
                    MessageKind::Text,
                    text.trim().to_string(),
                    None,
                )?;
                Ok(json!({ "message": msg, "snapshot": h.snapshot(Some(room_id)) }))
            }
            Some("send_local_files") => {
                if !h.is_running() {
                    return Err("服务已停止，请先启动局域网服务后再发送文件".into());
                }
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let paths: Vec<String> = request
                    .payload
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if paths.is_empty() {
                    return Err("请至少选择一个文件".into());
                }
                for path in paths {
                    h.add_local_file_message(room_id, &path)?;
                }
                to_json(h.snapshot(Some(room_id)))
            }
            Some("upload_chunk_begin") => {
                if !h.is_running() {
                    return Err("服务已停止，请先启动局域网服务后再发送图片或文件".into());
                }
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let filename = request
                    .payload
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("paste.png");
                let upload_id = h.begin_chunked_upload(room_id, filename)?;
                Ok(json!({ "upload_id": upload_id }))
            }
            Some("upload_chunk_append") => {
                use base64::engine::general_purpose::STANDARD as BASE64;
                use base64::Engine;
                let upload_id = string_field(&request.payload, "upload_id")?;
                let data_b64 = string_field(&request.payload, "data_base64")?;
                let bytes = BASE64
                    .decode(data_b64.as_bytes())
                    .map_err(|e| format!("分片数据解码失败: {e}"))?;
                let written = h.append_chunked_upload(&upload_id, &bytes)?;
                Ok(json!({ "written": written }))
            }
            Some("upload_chunk_finish") => {
                let upload_id = string_field(&request.payload, "upload_id")?;
                let text = request
                    .payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let msg = h.finish_chunked_upload(&upload_id, text)?;
                Ok(json!({ "message": msg, "snapshot": h.snapshot(Some(room_id)) }))
            }
            Some("upload_chunk_abort") => {
                if let Ok(upload_id) = string_field(&request.payload, "upload_id") {
                    h.abort_chunked_upload(&upload_id);
                }
                Ok(Value::Null)
            }
            Some("upload_attachment_base64") => {
                use base64::engine::general_purpose::STANDARD as BASE64;
                use base64::Engine;
                if !h.is_running() {
                    return Err("服务已停止，请先启动局域网服务后再发送图片或文件".into());
                }
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let filename = request
                    .payload
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("paste.png");
                let data_b64 = string_field(&request.payload, "data_base64")?;
                let text = request
                    .payload
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let bytes = BASE64
                    .decode(data_b64.as_bytes())
                    .map_err(|e| format!("图片/文件数据解码失败: {e}"))?;
                if bytes.is_empty() {
                    return Err("粘贴的文件内容为空".into());
                }
                if bytes.len() > 30 * 1024 * 1024 {
                    return Err("粘贴/拖入的单文件超过 30MB，请点击「发文件」选择发送".into());
                }
                let msg = h.save_uploaded_bytes(room_id, filename, &bytes, text)?;
                Ok(json!({ "message": msg, "snapshot": h.snapshot(Some(room_id)) }))
            }
            Some("paste_from_system_clipboard") => {
                if !h.is_running() {
                    return Err("服务已停止，请先启动局域网服务后再发送图片或文件".into());
                }
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                let receive_dir = h.effective_receive_dir();
                match read_system_clipboard_media(&receive_dir)? {
                    ClipboardMedia::Files(paths) => {
                        let mut count = 0usize;
                        for path in paths {
                            if h.add_local_file_message(room_id, &path).is_ok() {
                                count += 1;
                            }
                        }
                        if count == 0 {
                            return Ok(json!({ "kind": "none", "count": 0 }));
                        }
                        Ok(json!({
                            "kind": "files",
                            "count": count,
                            "snapshot": h.snapshot(Some(room_id)),
                        }))
                    }
                    ClipboardMedia::SavedImage(path) => {
                        h.add_managed_file_message(room_id, &path.to_string_lossy())?;
                        Ok(json!({
                            "kind": "image",
                            "count": 1,
                            "snapshot": h.snapshot(Some(room_id)),
                        }))
                    }
                    ClipboardMedia::None => Ok(json!({ "kind": "none", "count": 0 })),
                }
            }
            Some("get_attachment_data_url") => {
                use base64::engine::general_purpose::STANDARD as BASE64;
                use base64::Engine;
                let att_id = string_field(&request.payload, "id")?;
                let (_, att) = h
                    .find_attachment_with_room(&att_id)
                    .ok_or_else(|| "附件不存在".to_string())?;
                let meta = std::fs::metadata(&att.disk_path)
                    .map_err(|_| "本地图片文件已不存在".to_string())?;
                // SideWeave dylib ABI caps single JSON responses at 4 MB (~2.8 MB raw base64)
                if meta.len() > 2 * 1024 * 1024 {
                    return Ok(json!({
                        "chunked": true,
                        "mime": att.mime,
                        "size": meta.len(),
                    }));
                }
                let bytes = std::fs::read(&att.disk_path)
                    .map_err(|e| format!("读取本地图片失败: {e}"))?;
                let data_url = format!("data:{};base64,{}", att.mime, BASE64.encode(&bytes));
                Ok(json!({ "data_url": data_url, "chunked": false }))
            }
            Some("get_attachment_chunk") => {
                use base64::engine::general_purpose::STANDARD as BASE64;
                use base64::Engine;
                use std::io::{Read, Seek, SeekFrom};
                let att_id = string_field(&request.payload, "id")?;
                let offset = request
                    .payload
                    .get("offset")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let length = request
                    .payload
                    .get("length")
                    .and_then(Value::as_u64)
                    .unwrap_or(512 * 1024)
                    .min(512 * 1024) as usize;
                let (_, att) = h
                    .find_attachment_with_room(&att_id)
                    .ok_or_else(|| "附件不存在".to_string())?;
                let mut file = std::fs::File::open(&att.disk_path)
                    .map_err(|_| "本地图片文件已不存在".to_string())?;
                let total = file.metadata().map(|m| m.len()).unwrap_or(0);
                if total > 25 * 1024 * 1024 {
                    return Err("图片超过 25MB，请点击定位图标在本地查看".into());
                }
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("定位文件失败: {e}"))?;
                let mut buf = vec![0u8; length];
                let n = file
                    .read(&mut buf)
                    .map_err(|e| format!("读取文件失败: {e}"))?;
                buf.truncate(n);
                Ok(json!({
                    "data_base64": BASE64.encode(&buf),
                    "read": n,
                    "total": total,
                    "mime": att.mime,
                    "eof": offset + (n as u64) >= total || n == 0,
                }))
            }
            Some("delete_message") => {
                let id = string_field(&request.payload, "id")?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                h.delete_message(&id)?;
                to_json(h.snapshot(room_id))
            }
            Some("clear_room") => {
                let room_id = request
                    .payload
                    .get("room_id")
                    .and_then(Value::as_str)
                    .unwrap_or(ChatRoom::DEFAULT_ID);
                h.clear_room_messages(room_id)?;
                to_json(h.snapshot(Some(room_id)))
            }
            Some("save_mount") => {
                let raw = request
                    .payload
                    .get("mount")
                    .ok_or_else(|| "缺少 mount 字段".to_string())?;
                let mount: FolderMount =
                    serde_json::from_value(raw.clone()).map_err(|e| format!("目录配置无效: {e}"))?;
                h.upsert_mount(mount)?;
                if !h.is_running() {
                    let _ = server::start_server(h);
                }
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("delete_mount") => {
                let id = string_field(&request.payload, "id")?;
                h.delete_mount(&id)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("save_share") => {
                let raw = request
                    .payload
                    .get("share")
                    .ok_or_else(|| "缺少 share 字段".to_string())?;
                let share: QuickShare =
                    serde_json::from_value(raw.clone()).map_err(|e| format!("分享配置无效: {e}"))?;
                let saved = h.upsert_share(share)?;
                if !h.is_running() {
                    let _ = server::start_server(h);
                }
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                Ok(json!({ "saved": saved, "snapshot": h.snapshot(room_id) }))
            }
            Some("delete_share") => {
                let id = string_field(&request.payload, "id")?;
                h.delete_share(&id)?;
                let room_id = request.payload.get("room_id").and_then(Value::as_str);
                to_json(h.snapshot(room_id))
            }
            Some("get_qr_svg") => {
                let text = string_field(&request.payload, "text")?;
                let svg = qr::generate_qr_svg(&text)?;
                Ok(json!({ "svg": svg }))
            }
            Some("pick_directory") => {
                let title = request
                    .payload
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("选择文件夹");
                Ok(json!(pick_directory(title)?))
            }
            Some("pick_files") => Ok(json!(pick_files()?)),
            Some("reveal_attachment") => {
                let att_id = string_field(&request.payload, "id")?;
                let (_, att) = h
                    .find_attachment_with_room(&att_id)
                    .ok_or_else(|| "附件不存在".to_string())?;
                reveal_in_explorer(Path::new(&att.disk_path))?;
                Ok(Value::Null)
            }
            Some("open_receive_dir") => {
                let dir = h.effective_receive_dir();
                open_folder(&dir)?;
                Ok(Value::Null)
            }
            Some("copy_text") => {
                let text = string_field(&request.payload, "text")?;
                context
                    .clipboard()
                    .write_text(&text)
                    .map_err(|e| e.message)?;
                Ok(Value::Null)
            }
            Some("open_url") => {
                let url = string_field(&request.payload, "url")?;
                validate_http_url(&url)?;
                context
                    .system()
                    .open_external(&url)
                    .map_err(|e| e.message)?;
                Ok(Value::Null)
            }
            Some(method) => Err(format!("未知方法: {method}")),
            None => Err("缺少方法名称".into()),
        }
    }
}

impl Plugin for LanHubPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn handle(&mut self, request: PluginRequest, context: &PluginContext) -> PluginResponse {
        let h = hub();
        match request.kind {
            PluginRequestKind::Activate => {
                h.notifier.set_services(Some(context.services_arc()));
                h.reload_from_disk();
                success_response(&request, Value::Null)
            }
            PluginRequestKind::Deactivate | PluginRequestKind::Shutdown => {
                server::stop_server(h);
                h.clear_all_sessions();
                h.notifier.set_services(None);
                success_response(&request, Value::Null)
            }
            PluginRequestKind::Call => match self.call(&request, context) {
                Ok(result) => success_response(&request, result),
                Err(message) => PluginResponse {
                    request_id: request.request_id,
                    plugin_id: request.plugin_id,
                    ok: false,
                    result: Value::Null,
                    error: Some(PluginError {
                        code: ErrorCode::InvalidRequest,
                        message,
                    }),
                },
            },
            PluginRequestKind::GetInfo => success_response(&request, Value::Null),
        }
    }
}

impl Drop for LanHubPlugin {
    fn drop(&mut self) {
        let h = hub();
        server::stop_server(h);
        h.notifier.set_services(None);
    }
}

fn handle_get_preview() -> Result<Value, String> {
    let h = hub();
    let running = h.is_running();
    let (lan_ip, lan_url, _, _, _) = h.compute_urls();
    let ext_peers = h.external_online_count();
    let mounts_count = h.list_mounts().into_iter().filter(|m| m.enabled).count();
    let proto = if h.tls_is_active() { "HTTPS" } else { "HTTP" };
    let host_label = if lan_ip.is_empty() {
        "未检测到局域网".into()
    } else {
        lan_ip
    };
    Ok(json!({
        "title": "局域网互传台",
        "status": if running { "online" } else { "offline" },
        "stateText": if running { format!("运行中 · {proto} :{}", h.running_port()) } else { "已停止".into() },
        "statusText": if running {
            format!("{host_label} · {ext_peers} 台外部在线 · {mounts_count} 个共享目录")
        } else {
            "服务已停止 · 打开插件可一键启动".into()
        },
        "subtitle": if running { lan_url } else { "局域网服务未运行".into() },
        "metrics": [
            { "label": "服务状态", "value": if running { "运行中" } else { "已停止" } },
            { "label": "外部在线", "value": ext_peers.to_string() }
        ],
        "actions": [
            { "id": "open", "label": "打开互传台", "primary": true }
        ]
    }))
}

fn suggest_free_port() -> Result<u16, String> {
    for port in 12026u16..=12150u16 {
        if TcpListener::bind(("0.0.0.0", port)).is_ok() {
            return Ok(port);
        }
    }
    Err("没有找到可用的空闲端口".into())
}

fn validate_http_url(raw: &str) -> Result<(), String> {
    let parsed = url::Url::parse(raw.trim()).map_err(|_| "链接格式无效".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅支持打开 http:// 或 https:// 链接".into());
    }
    Ok(())
}

fn to_json<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn string_field(payload: &Value, key: &str) -> Result<String, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("缺少字段: {key}"))
}

fn parse_string_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn pick_directory(title: &str) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let title = title.replace('\'', "''");
        let script = format!(
            r#"
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$dialog = New-Object System.Windows.Forms.OpenFileDialog
$dialog.Title = '{title}'
$dialog.ValidateNames = $false
$dialog.CheckFileExists = $false
$dialog.CheckPathExists = $true
$dialog.FileName = '选择此文件夹'
if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{
    $selected = Split-Path -Parent $dialog.FileName
    if (Test-Path -LiteralPath $selected -PathType Container) {{
        Write-Output $selected
    }}
}}
"#
        );
        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command"])
            .arg(script)
            .output()
            .map_err(|e| format!("无法打开文件夹选择器: {e}"))?;
        if !output.status.success() {
            return Err("选择文件夹失败".into());
        }
        let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok((!selected.is_empty()).then_some(selected))
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Err("当前平台暂不支持".into())
    }
}

fn pick_files() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$dialog = New-Object System.Windows.Forms.OpenFileDialog
$dialog.Title = '选择要发送或分享的文件'
$dialog.Multiselect = $true
if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    foreach ($f in $dialog.FileNames) { Write-Output $f }
}
"#;
        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command"])
            .arg(script)
            .output()
            .map_err(|e| format!("无法打开文件选择器: {e}"))?;
        if !output.status.success() {
            return Err("选择文件失败".into());
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect())
    }
    #[cfg(not(windows))]
    {
        Err("当前平台暂不支持".into())
    }
}

fn pick_single_file(title: &str) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let title = title.replace('\'', "''");
        let script = format!(
            r#"
Add-Type -AssemblyName System.Windows.Forms
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$dialog = New-Object System.Windows.Forms.OpenFileDialog
$dialog.Title = '{title}'
$dialog.Filter = 'PEM / Cert / Key (*.pem;*.crt;*.cer;*.key)|*.pem;*.crt;*.cer;*.key|All files (*.*)|*.*'
if ($dialog.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{
    Write-Output $dialog.FileName
}}
"#
        );
        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command"])
            .arg(script)
            .output()
            .map_err(|e| format!("无法打开文件选择器: {e}"))?;
        if !output.status.success() {
            return Err("选择文件失败".into());
        }
        let selected = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok((!selected.is_empty()).then_some(selected))
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        Err("当前平台暂不支持".into())
    }
}

enum ClipboardMedia {
    Files(Vec<String>),
    SavedImage(std::path::PathBuf),
    None,
}

fn read_system_clipboard_media(receive_dir: &Path) -> Result<ClipboardMedia, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let _ = std::fs::create_dir_all(receive_dir);
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let short_id = &uuid::Uuid::new_v4().simple().to_string()[..6];
        let dest_png = receive_dir.join(format!("paste_{stamp}_{short_id}.png"));
        let dest_escaped = dest_png.to_string_lossy().replace('\'', "''");

        let script = format!(
            r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$dest = '{dest_escaped}'
for ($attempt = 0; $attempt -lt 4; $attempt++) {{
    try {{
        if ([System.Windows.Forms.Clipboard]::ContainsFileDropList()) {{
            $list = [System.Windows.Forms.Clipboard]::GetFileDropList()
            foreach ($f in $list) {{
                if (Test-Path -LiteralPath $f -PathType Leaf) {{
                    Write-Output ("FILE:" + $f)
                }}
            }}
            break
        }}
        $saved = $false
        if ([System.Windows.Forms.Clipboard]::ContainsData('PNG')) {{
            $ms = [System.Windows.Forms.Clipboard]::GetData('PNG')
            if ($ms -is [System.IO.MemoryStream]) {{
                [System.IO.File]::WriteAllBytes($dest, $ms.ToArray())
                $ms.Dispose()
                $saved = $true
            }}
        }}
        if (-not $saved -and [System.Windows.Forms.Clipboard]::ContainsImage()) {{
            $img = [System.Windows.Forms.Clipboard]::GetImage()
            if ($null -ne $img) {{
                $img.Save($dest, [System.Drawing.Imaging.ImageFormat]::Png)
                $img.Dispose()
                $saved = $true
            }}
        }}
        if ($saved -and (Test-Path -LiteralPath $dest -PathType Leaf)) {{
            Write-Output ("IMAGE:" + $dest)
        }}
        break
    }} catch {{
        Start-Sleep -Milliseconds 45
    }}
}}
"#
        );

        let output = Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command"])
            .arg(script)
            .output()
            .map_err(|e| format!("读取系统剪贴板失败: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("读取系统剪贴板失败: {}", stderr.trim()));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut files = Vec::new();
        for line in stdout.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if let Some(p) = line.strip_prefix("FILE:") {
                files.push(p.to_string());
            } else if let Some(p) = line.strip_prefix("IMAGE:") {
                return Ok(ClipboardMedia::SavedImage(std::path::PathBuf::from(p)));
            }
        }
        if !files.is_empty() {
            return Ok(ClipboardMedia::Files(files));
        }
        Ok(ClipboardMedia::None)
    }
    #[cfg(not(windows))]
    {
        let _ = receive_dir;
        Ok(ClipboardMedia::None)
    }
}

fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("文件已不存在".into());
    }
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", path.to_string_lossy()))
            .spawn()
            .map_err(|e| format!("无法打开资源管理器: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("当前平台暂不支持".into())
    }
}

fn open_folder(dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("无法打开目录: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("当前平台暂不支持".into())
    }
}

#[cfg(test)]
mod tests;
