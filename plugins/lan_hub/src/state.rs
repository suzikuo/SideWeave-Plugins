use crate::models::{
    format_size, AttachmentView, AuthMode, ChatMessage, ChatRoom, FolderMount, FolderMountView,
    FolderPermission, MessageKind, OnlinePeerInfo, PersistedAttachment, QuickShare, QuickShareView,
    RoomMemberStatus, RoomSummary, ServerConfig, SnapshotView, StoredMessage, TlsInfoView,
    UserAccount, UserView,
};
use crate::network;
use crate::storage::{self, PersistedData};
use chrono::Local;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sideweave_plugin_api::{PluginEvent, PluginId};
use sideweave_plugin_sdk::{DesktopNotificationKind, DesktopNotificationOptions, HostServices};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tokio::sync::{broadcast, oneshot, watch};

const MAX_MESSAGES_PER_ROOM: usize = 300;
const HASH_ROUNDS: usize = 20_000;

#[derive(Clone, Default)]
pub struct HostNotifier {
    services: Arc<Mutex<Option<Arc<dyn HostServices>>>>,
}

impl HostNotifier {
    pub fn set_services(&self, services: Option<Arc<dyn HostServices>>) {
        *self
            .services
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = services;
    }

    pub fn publish_event(&self, topic: &str, payload: Value) {
        let services = self
            .services
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(svc) = services {
            if let Ok(plugin_id) = PluginId::new("lan_hub") {
                let _ = svc.events().publish(PluginEvent {
                    plugin_id,
                    topic: topic.to_string(),
                    payload,
                });
            }
        }
    }

    pub fn notify_desktop(&self, title: &str, body: &str, kind: DesktopNotificationKind) {
        let services = self
            .services
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(svc) = services {
            let options = DesktopNotificationOptions::new(title, body).with_kind(kind);
            let _ = svc.notification().show_desktop(&options);
        }
    }
}

#[derive(Debug, Clone)]
pub struct UserSession {
    pub username: String,
    pub display_name: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct TlsRuntimeState {
    pub active: bool,
    pub using_custom: bool,
    pub ca_cert_pem: String,
    pub ca_cert_path: PathBuf,
    pub san_ips: Vec<String>,
    pub fingerprint_sha256: String,
    pub last_error: Option<String>,
}

pub struct RunningServerHandle {
    pub port: u16,
    pub stop: Arc<AtomicBool>,
    pub shutdown_tx: watch::Sender<bool>,
    pub done_rx: Option<oneshot::Receiver<()>>,
}

#[derive(Debug, Clone)]
pub struct PendingUpload {
    pub room_id: String,
    pub filename: String,
    pub part_path: PathBuf,
    pub total_bytes: u64,
}

pub struct HubState {
    data: RwLock<PersistedData>,
    sessions: Mutex<HashMap<String, UserSession>>,
    pending_uploads: Mutex<HashMap<String, PendingUpload>>,
    online_clients: RwLock<HashMap<String, OnlinePeerInfo>>,
    tls_state: RwLock<TlsRuntimeState>,
    pub server_handle: Mutex<Option<RunningServerHandle>>,
    pub ws_tx: broadcast::Sender<String>,
    pub online_peers: AtomicUsize,
    pub notifier: HostNotifier,
}

impl Default for HubState {
    fn default() -> Self {
        Self::new()
    }
}

impl HubState {
    pub fn new() -> Self {
        let (ws_tx, _) = broadcast::channel(256);
        let loaded = storage::load_data();
        Self {
            data: RwLock::new(loaded),
            sessions: Mutex::new(HashMap::new()),
            pending_uploads: Mutex::new(HashMap::new()),
            online_clients: RwLock::new(HashMap::new()),
            tls_state: RwLock::new(TlsRuntimeState::default()),
            server_handle: Mutex::new(None),
            ws_tx,
            online_peers: AtomicUsize::new(0),
            notifier: HostNotifier::default(),
        }
    }

    pub fn register_online_peer(&self, info: OnlinePeerInfo) -> usize {
        let count = {
            let mut map = self
                .online_clients
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.insert(info.conn_id.clone(), info);
            map.len()
        };
        self.online_peers.store(count, Ordering::Relaxed);
        self.broadcast_ws(
            "peers",
            json!({
                "online_peers": count,
                "external_online_count": self.external_online_count(),
            }),
        );
        count
    }

    pub fn update_online_peer(
        &self,
        conn_id: &str,
        display_name: Option<String>,
        active_room_id: Option<String>,
    ) {
        let changed = {
            let mut map = self
                .online_clients
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(peer) = map.get_mut(conn_id) {
                let mut dirty = false;
                if let Some(dn) = display_name {
                    let clean: String = dn.trim().chars().take(32).collect();
                    if !clean.is_empty() && peer.username.is_none() && !peer.is_host && peer.display_name != clean {
                        peer.display_name = clean;
                        dirty = true;
                    }
                }
                if let Some(rid) = active_room_id {
                    let clean = rid.trim().to_string();
                    if !clean.is_empty() && peer.active_room_id != clean {
                        peer.active_room_id = clean;
                        dirty = true;
                    }
                }
                dirty
            } else {
                false
            }
        };
        if changed {
            self.broadcast_ws(
                "peers",
                json!({
                    "online_peers": self.online_peer_count(),
                    "external_online_count": self.external_online_count(),
                }),
            );
        }
    }

    pub fn unregister_online_peer(&self, conn_id: &str) -> usize {
        let count = {
            let mut map = self
                .online_clients
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.remove(conn_id);
            map.len()
        };
        self.online_peers.store(count, Ordering::Relaxed);
        self.broadcast_ws(
            "peers",
            json!({
                "online_peers": count,
                "external_online_count": self.external_online_count(),
            }),
        );
        count
    }

    pub fn clear_online_peers(&self) {
        self.online_clients
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        self.online_peers.store(0, Ordering::Relaxed);
    }

    pub fn list_online_clients(&self) -> Vec<OnlinePeerInfo> {
        let mut list: Vec<OnlinePeerInfo> = self
            .online_clients
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.is_host
                .cmp(&a.is_host)
                .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
                .then_with(|| a.ip.cmp(&b.ip))
        });
        list
    }

    pub fn external_online_count(&self) -> usize {
        self.online_clients
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|c| !c.is_host)
            .count()
    }

    pub fn room_members_status(&self, room_id: &str) -> Vec<RoomMemberStatus> {
        let cfg = self.config();
        let running = self.is_running();
        let clients = self.list_online_clients();
        let mut members = Vec::new();

        // Always include Host desktop first
        let host_in_room = clients
            .iter()
            .any(|c| c.is_host && c.active_room_id == room_id);
        members.push(RoomMemberStatus {
            key: "__host__".into(),
            username: None,
            display_name: cfg.device_name.clone(),
            is_host: true,
            online: running,
            in_room: running && (host_in_room || clients.iter().all(|c| !c.is_host)),
            ips: vec!["127.0.0.1".into()],
            device_count: usize::from(running),
        });

        if cfg.auth_mode == AuthMode::Account {
            let guard = self
                .data
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room_opt = guard.rooms.iter().find(|r| r.id == room_id);
            let mut user_items = Vec::new();
            for user in &guard.users {
                if !user.enabled {
                    continue;
                }
                let allowed = match room_opt {
                    Some(room) if room_is_restricted(room) => room
                        .allowed_users
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&user.username)),
                    Some(_) => true,
                    None => false,
                };
                if !allowed {
                    continue;
                }
                let matched: Vec<&OnlinePeerInfo> = clients
                    .iter()
                    .filter(|c| {
                        !c.is_host
                            && c.username
                                .as_deref()
                                .is_some_and(|u| u.eq_ignore_ascii_case(&user.username))
                    })
                    .collect();
                let mut ips = Vec::new();
                for c in &matched {
                    if !ips.contains(&c.ip) {
                        ips.push(c.ip.clone());
                    }
                }
                let in_room = matched.iter().any(|c| c.active_room_id == room_id);
                user_items.push(RoomMemberStatus {
                    key: format!("user:{}", user.username.to_ascii_lowercase()),
                    username: Some(user.username.clone()),
                    display_name: user.display_name.clone(),
                    is_host: false,
                    online: !matched.is_empty(),
                    in_room,
                    ips,
                    device_count: matched.len(),
                });
            }
            user_items.sort_by(|a, b| {
                b.online
                    .cmp(&a.online)
                    .then_with(|| b.in_room.cmp(&a.in_room))
                    .then_with(|| {
                        a.display_name
                            .to_lowercase()
                            .cmp(&b.display_name.to_lowercase())
                    })
            });
            members.extend(user_items);
        } else {
            for c in clients.into_iter().filter(|c| !c.is_host) {
                members.push(RoomMemberStatus {
                    key: format!("peer:{}", c.conn_id),
                    username: None,
                    display_name: c.display_name,
                    is_host: false,
                    online: true,
                    in_room: c.active_room_id == room_id,
                    ips: vec![c.ip],
                    device_count: 1,
                });
            }
        }

        members
    }

    pub fn set_tls_bundle(&self, bundle: Option<&crate::tls::TlsBundle>, error: Option<String>) {
        let mut guard = self
            .tls_state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(b) = bundle {
            guard.active = true;
            guard.using_custom = b.using_custom;
            guard.ca_cert_pem = b.ca_cert_pem.clone();
            guard.ca_cert_path = b.ca_cert_path.clone();
            guard.san_ips = b.san_ips.clone();
            guard.fingerprint_sha256 = b.fingerprint_sha256.clone();
            guard.last_error = None;
        } else {
            guard.active = false;
            guard.last_error = error;
        }
    }

    pub fn tls_runtime(&self) -> TlsRuntimeState {
        self.tls_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn tls_is_active(&self) -> bool {
        self.tls_state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
    }

    pub fn reload_from_disk(&self) {
        let loaded = storage::load_data();
        *self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = loaded;
    }

    pub fn config(&self) -> ServerConfig {
        self.data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .config
            .clone()
    }

    pub fn effective_receive_dir(&self) -> PathBuf {
        let custom = self.config().receive_dir.trim().to_string();
        if !custom.is_empty() {
            let p = PathBuf::from(&custom);
            if p.is_dir() || fs::create_dir_all(&p).is_ok() {
                return p;
            }
        }
        let fallback = storage::default_receive_dir();
        let _ = fs::create_dir_all(&fallback);
        fallback
    }

    pub fn is_running(&self) -> bool {
        self.server_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|h| !h.stop.load(Ordering::Relaxed))
    }

    pub fn running_port(&self) -> u16 {
        self.server_handle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .filter(|h| !h.stop.load(Ordering::Relaxed))
            .map(|h| h.port)
            .unwrap_or_else(|| self.config().port)
    }

    pub fn online_peer_count(&self) -> usize {
        self.online_peers.load(Ordering::Relaxed)
    }

    pub fn broadcast_ws(&self, event_type: &str, payload: Value) {
        let text = json!({
            "type": event_type,
            "payload": payload,
        })
        .to_string();
        let _ = self.ws_tx.send(text);
        self.notifier
            .publish_event("hub_updated", json!({ "event": event_type }));
    }

    pub fn check_pin(&self, provided: Option<&str>) -> bool {
        let cfg_pin = self.config().access_pin;
        let expected = cfg_pin.trim();
        if expected.is_empty() {
            return true;
        }
        provided.map(str::trim) == Some(expected)
    }

    pub fn update_config(&self, mut next: ServerConfig) -> Result<ServerConfig, String> {
        if !(1024..=65535).contains(&next.port) {
            return Err("端口必须在 1024 - 65535 之间".into());
        }
        next.device_name = next.device_name.trim().chars().take(32).collect();
        if next.device_name.is_empty() {
            next.device_name = "本机电脑".into();
        }
        next.access_pin = next.access_pin.trim().chars().take(32).collect();
        next.preferred_lan_ip = next.preferred_lan_ip.trim().to_string();
        next.tls_cert_path = next.tls_cert_path.trim().to_string();
        next.tls_key_path = next.tls_key_path.trim().to_string();
        next.receive_dir = next.receive_dir.trim().to_string();
        if !next.receive_dir.is_empty() {
            let path = Path::new(&next.receive_dir);
            if !path.is_dir() {
                fs::create_dir_all(path)
                    .map_err(|e| format!("收件目录无效且无法创建: {e}"))?;
            }
        }

        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.config = next.clone();
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("config_updated", json!({ "auth_mode": next.auth_mode }));
        Ok(next)
    }

    // ---------------- Users & Sessions ----------------

    pub fn list_users(&self) -> Vec<UserView> {
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut list: Vec<UserView> = guard
            .users
            .iter()
            .map(|u| {
                let active_sessions = sessions
                    .values()
                    .filter(|s| s.username.eq_ignore_ascii_case(&u.username))
                    .count();
                UserView {
                    username: u.username.clone(),
                    display_name: u.display_name.clone(),
                    enabled: u.enabled,
                    created_at_label: u.created_at_label.clone(),
                    active_sessions,
                }
            })
            .collect();
        list.sort_by_key(|u| u.username.to_ascii_lowercase());
        list
    }

    pub fn add_user(
        &self,
        raw_username: &str,
        display_name: &str,
        password: &str,
    ) -> Result<(), String> {
        let username = validate_username(raw_username)?;
        if password.is_empty() {
            return Err("密码不能为空".into());
        }
        let dname = if display_name.trim().is_empty() {
            username.clone()
        } else {
            display_name.trim().chars().take(32).collect()
        };
        let password_hash = hash_password(password);

        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .users
            .iter()
            .any(|u| u.username.eq_ignore_ascii_case(&username))
        {
            return Err(format!("用户名「{username}」已存在"));
        }
        guard.users.push(UserAccount {
            username,
            display_name: dname,
            password_hash,
            enabled: true,
            created_at_label: Local::now().format("%Y-%m-%d %H:%M").to_string(),
        });
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("users_updated", json!({}));
        Ok(())
    }

    pub fn update_user(
        &self,
        username: &str,
        display_name: Option<&str>,
        enabled: Option<bool>,
        new_password: Option<&str>,
    ) -> Result<(), String> {
        let mut need_revoke = false;
        let updated_display_name: Option<String>;
        {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let user = guard
                .users
                .iter_mut()
                .find(|u| u.username.eq_ignore_ascii_case(username))
                .ok_or_else(|| "用户不存在".to_string())?;
            if let Some(dn) = display_name {
                let clean: String = dn.trim().chars().take(32).collect();
                if !clean.is_empty() {
                    user.display_name = clean;
                }
            }
            if let Some(en) = enabled {
                user.enabled = en;
                if !en {
                    need_revoke = true;
                }
            }
            if let Some(pw) = new_password {
                if !pw.is_empty() {
                    user.password_hash = hash_password(pw);
                    need_revoke = true;
                }
            }
            updated_display_name = Some(user.display_name.clone());
            storage::save_data(&guard)?;
        }

        if need_revoke {
            self.revoke_user_sessions(username);
        } else if let Some(dn) = updated_display_name {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for sess in sessions.values_mut() {
                if sess.username.eq_ignore_ascii_case(username) {
                    sess.display_name = dn.clone();
                }
            }
        }
        self.broadcast_ws("users_updated", json!({}));
        Ok(())
    }

    pub fn delete_user(&self, username: &str) -> Result<(), String> {
        {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = guard.users.len();
            guard
                .users
                .retain(|u| !u.username.eq_ignore_ascii_case(username));
            if guard.users.len() == before {
                return Err("用户不存在".into());
            }
            for room in &mut guard.rooms {
                room.allowed_users
                    .retain(|u| !u.eq_ignore_ascii_case(username));
            }
            for mount in &mut guard.mounts {
                mount
                    .allowed_users
                    .retain(|u| !u.eq_ignore_ascii_case(username));
                mount
                    .user_permissions
                    .retain(|u, _| !u.eq_ignore_ascii_case(username));
            }
            storage::save_data(&guard)?;
        }
        self.revoke_user_sessions(username);
        self.broadcast_ws("users_updated", json!({}));
        Ok(())
    }

    pub fn authenticate_user(
        &self,
        username: &str,
        password: &str,
    ) -> Result<(String, UserSession), String> {
        let user = {
            let guard = self
                .data
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .users
                .iter()
                .find(|u| u.username.eq_ignore_ascii_case(username.trim()))
                .cloned()
        };
        let Some(user) = user else {
            return Err("用户名或密码不正确".into());
        };
        if !user.enabled {
            return Err("该账号已被管理员停用".into());
        }
        if !verify_password(&user.password_hash, password) {
            return Err("用户名或密码不正确".into());
        }
        let token = format!(
            "lh_u_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let session = UserSession {
            username: user.username,
            display_name: user.display_name,
            created_at_ms: Local::now().timestamp_millis(),
        };
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sessions.len() >= 1024 {
            if let Some(first_key) = sessions.keys().next().cloned() {
                sessions.remove(&first_key);
            }
        }
        sessions.insert(token.clone(), session.clone());
        drop(sessions);
        self.notifier
            .publish_event("hub_updated", json!({ "event": "user_login" }));
        Ok((token, session))
    }

    pub fn resolve_session(&self, token: &str) -> Option<UserSession> {
        let sess = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(token.trim())
            .cloned()?;
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let user = guard
            .users
            .iter()
            .find(|u| u.username.eq_ignore_ascii_case(&sess.username))?;
        if !user.enabled {
            return None;
        }
        Some(UserSession {
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            created_at_ms: sess.created_at_ms,
        })
    }

    pub fn logout_session(&self, token: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(token.trim());
        self.notifier
            .publish_event("hub_updated", json!({ "event": "user_logout" }));
    }

    pub fn revoke_user_sessions(&self, username: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_, s| !s.username.eq_ignore_ascii_case(username));
        self.broadcast_ws(
            "session_revoked",
            json!({ "username": username.to_ascii_lowercase() }),
        );
    }

    pub fn clear_all_sessions(&self) {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    // ---------------- Access Checks ----------------

    pub fn can_access_room(&self, room_id: &str, username: Option<&str>) -> bool {
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(room) = guard.rooms.iter().find(|r| r.id == room_id) else {
            return false;
        };
        if guard.config.auth_mode != AuthMode::Account || !room_is_restricted(room) {
            return true;
        }
        let Some(u) = username else {
            return true; // Host / quick mode
        };
        room.allowed_users
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(u))
    }

    pub fn effective_mount_access(
        &self,
        mount: &FolderMount,
        username: Option<&str>,
    ) -> (bool, bool) {
        if !mount.enabled {
            return (false, false);
        }
        if self.config().auth_mode != AuthMode::Account {
            return (mount.allow_read, mount.allow_upload);
        }
        let Some(u) = username else {
            return (mount.allow_read, mount.allow_upload); // Host desktop
        };
        if !mount_is_restricted(mount) {
            return (mount.allow_read, mount.allow_upload);
        }
        if let Some((_, perm)) = mount
            .user_permissions
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(u))
        {
            return match perm {
                FolderPermission::ReadWrite => (true, true),
                FolderPermission::Read => (true, false),
                FolderPermission::None => (false, false),
            };
        }
        // Backward compatibility if only legacy `allowed_users` was populated
        if mount.user_permissions.is_empty()
            && mount
                .allowed_users
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(u))
        {
            return (mount.allow_read, mount.allow_upload);
        }
        (false, false)
    }

    pub fn can_access_mount(&self, mount: &FolderMount, username: Option<&str>) -> bool {
        let (r, w) = self.effective_mount_access(mount, username);
        r || w
    }

    pub fn set_user_access(
        &self,
        username: &str,
        room_ids: Vec<String>,
        folder_perms: BTreeMap<String, FolderPermission>,
    ) -> Result<(), String> {
        {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let target_user = guard
                .users
                .iter()
                .find(|u| u.username.eq_ignore_ascii_case(username))
                .map(|u| u.username.clone())
                .ok_or_else(|| "用户不存在".to_string())?;
            let target_lower = target_user.to_ascii_lowercase();
            let all_users: Vec<String> = guard.users.iter().map(|u| u.username.clone()).collect();

            for room in &mut guard.rooms {
                let want_access = room_ids.iter().any(|id| id == &room.id);
                if !room_is_restricted(room) {
                    if !want_access {
                        room.restrict_users = true;
                        room.allowed_users = all_users
                            .iter()
                            .filter(|u| !u.eq_ignore_ascii_case(&target_user))
                            .cloned()
                            .collect();
                    }
                } else {
                    room.restrict_users = true;
                    room.allowed_users
                        .retain(|u| !u.eq_ignore_ascii_case(&target_user));
                    if want_access {
                        room.allowed_users.push(target_user.clone());
                    }
                }
            }

            for mount in &mut guard.mounts {
                let want_perm = folder_perms
                    .get(&mount.id)
                    .copied()
                    .unwrap_or(FolderPermission::None);
                let default_perm = default_mount_permission(mount);

                if !mount_is_restricted(mount) {
                    if want_perm != default_perm {
                        mount.restrict_users = true;
                        mount.user_permissions.clear();
                        if default_perm != FolderPermission::None {
                            for other in &all_users {
                                if !other.eq_ignore_ascii_case(&target_user) {
                                    mount
                                        .user_permissions
                                        .insert(other.to_ascii_lowercase(), default_perm);
                                }
                            }
                        }
                        if want_perm != FolderPermission::None {
                            mount.user_permissions.insert(target_lower.clone(), want_perm);
                        }
                        mount.allowed_users = mount.user_permissions.keys().cloned().collect();
                    }
                } else {
                    mount.restrict_users = true;
                    if mount.user_permissions.is_empty() && !mount.allowed_users.is_empty() {
                        if default_perm != FolderPermission::None {
                            for u in &mount.allowed_users {
                                mount
                                    .user_permissions
                                    .insert(u.to_ascii_lowercase(), default_perm);
                            }
                        }
                    }
                    mount
                        .user_permissions
                        .retain(|k, _| !k.eq_ignore_ascii_case(&target_user));
                    if want_perm != FolderPermission::None {
                        mount.user_permissions.insert(target_lower.clone(), want_perm);
                    }
                    mount.allowed_users = mount.user_permissions.keys().cloned().collect();
                }
            }

            storage::save_data(&guard)?;
        }
        self.broadcast_ws("rooms_updated", json!({}));
        self.broadcast_ws("mounts_updated", json!({}));
        Ok(())
    }

    // ---------------- Rooms & Messages ----------------

    pub fn list_rooms_for(&self, username: Option<&str>) -> Vec<RoomSummary> {
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let account_mode = guard.config.auth_mode == AuthMode::Account;
        guard
            .rooms
            .iter()
            .filter(|room| {
                if !account_mode || !room_is_restricted(room) {
                    return true;
                }
                match username {
                    None => true,
                    Some(u) => room
                        .allowed_users
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(u)),
                }
            })
            .map(|room| {
                let count = guard
                    .messages
                    .iter()
                    .filter(|m| m.room_id == room.id)
                    .count();
                RoomSummary {
                    id: room.id.clone(),
                    name: room.name.clone(),
                    is_default: room.is_default,
                    restrict_users: room_is_restricted(room),
                    allowed_users: room.allowed_users.clone(),
                    message_count: count,
                }
            })
            .collect()
    }

    pub fn create_room(
        &self,
        raw_name: &str,
        allowed_users: Vec<String>,
    ) -> Result<ChatRoom, String> {
        self.create_room_with_restriction(raw_name, !allowed_users.is_empty(), allowed_users)
    }

    pub fn create_room_with_restriction(
        &self,
        raw_name: &str,
        restrict_users: bool,
        allowed_users: Vec<String>,
    ) -> Result<ChatRoom, String> {
        let name: String = raw_name.trim().chars().take(32).collect();
        if name.is_empty() {
            return Err("频道名称不能为空".into());
        }
        let cleaned = clean_user_list(allowed_users);
        let restricted = restrict_users || !cleaned.is_empty();
        let room = ChatRoom {
            id: format!("rm_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
            name,
            is_default: false,
            restrict_users: restricted,
            allowed_users: if restricted { cleaned } else { Vec::new() },
            created_at_ms: Local::now().timestamp_millis(),
        };
        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.rooms.push(room.clone());
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("rooms_updated", json!({ "room_id": room.id }));
        Ok(room)
    }

    pub fn update_room(
        &self,
        room_id: &str,
        raw_name: &str,
        restrict_users: bool,
        allowed_users: Vec<String>,
    ) -> Result<ChatRoom, String> {
        let name: String = raw_name.trim().chars().take(32).collect();
        if name.is_empty() {
            return Err("频道名称不能为空".into());
        }
        let cleaned = clean_user_list(allowed_users);
        let restricted = restrict_users || !cleaned.is_empty();
        let updated = {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let room = guard
                .rooms
                .iter_mut()
                .find(|r| r.id == room_id)
                .ok_or_else(|| "频道不存在".to_string())?;
            room.name = name;
            room.restrict_users = restricted;
            room.allowed_users = if restricted { cleaned } else { Vec::new() };
            let cloned = room.clone();
            storage::save_data(&guard)?;
            cloned
        };
        self.broadcast_ws("rooms_updated", json!({ "room_id": updated.id }));
        Ok(updated)
    }

    pub fn delete_room(&self, room_id: &str) -> Result<(), String> {
        if room_id == ChatRoom::DEFAULT_ID {
            return Err("默认「随手传」频道不可删除".into());
        }
        let mut files_to_clean = Vec::new();
        {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let before = guard.rooms.len();
            guard.rooms.retain(|r| r.id != room_id);
            if guard.rooms.len() == before {
                return Err("频道不存在".into());
            }
            guard.messages.retain(|m| {
                if m.room_id == room_id {
                    if let Some(att) = &m.attachment {
                        if att.managed {
                            files_to_clean.push(att.disk_path.clone());
                        }
                    }
                    false
                } else {
                    true
                }
            });
            storage::save_data(&guard)?;
        }
        for path in files_to_clean {
            let _ = fs::remove_file(path);
        }
        self.broadcast_ws("rooms_updated", json!({ "deleted_room_id": room_id }));
        Ok(())
    }

    pub fn add_message(
        &self,
        room_id: &str,
        sender_name: String,
        sender_ip: String,
        from_host: bool,
        kind: MessageKind,
        text: String,
        attachment: Option<PersistedAttachment>,
    ) -> Result<ChatMessage, String> {
        let now = Local::now();
        let clean_sender: String = sender_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(32)
            .collect();
        let final_sender = if clean_sender.is_empty() {
            if from_host {
                self.config().device_name
            } else {
                "局域网设备".into()
            }
        } else {
            clean_sender
        };

        let mut evicted_files = Vec::new();
        let stored = {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let target_room = if guard.rooms.iter().any(|r| r.id == room_id) {
                room_id.to_string()
            } else {
                ChatRoom::DEFAULT_ID.to_string()
            };
            let msg = StoredMessage {
                id: format!("msg_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
                room_id: target_room.clone(),
                sender_name: final_sender.clone(),
                sender_ip,
                from_host,
                kind,
                text,
                attachment,
                created_at_ms: now.timestamp_millis(),
                time_label: now.format("%H:%M:%S").to_string(),
            };
            guard.messages.push(msg.clone());

            let mut count = guard
                .messages
                .iter()
                .filter(|m| m.room_id == target_room)
                .count();
            if count > MAX_MESSAGES_PER_ROOM {
                let mut i = 0;
                while count > MAX_MESSAGES_PER_ROOM && i < guard.messages.len() {
                    if guard.messages[i].room_id == target_room {
                        let removed = guard.messages.remove(i);
                        if let Some(att) = removed.attachment {
                            if att.managed {
                                evicted_files.push(att.disk_path);
                            }
                        }
                        count -= 1;
                    } else {
                        i += 1;
                    }
                }
            }
            storage::save_data(&guard)?;
            msg
        };

        for path in evicted_files {
            let _ = fs::remove_file(path);
        }

        let view = self.to_message_view(&stored);
        self.broadcast_ws("message", json!(view));

        if !from_host && self.config().notify_on_message {
            let preview = if let Some(att) = &view.attachment {
                format!("发来文件：{} ({})", att.filename, att.size_label)
            } else {
                view.text.chars().take(60).collect()
            };
            self.notifier.notify_desktop(
                &format!("局域网互传 · {}", view.sender_name),
                &preview,
                DesktopNotificationKind::Info,
            );
        }

        Ok(view)
    }

    pub fn delete_message(&self, message_id: &str) -> Result<(), String> {
        let mut to_remove: Option<String> = None;
        let room_id = {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(pos) = guard.messages.iter().position(|m| m.id == message_id) {
                let removed = guard.messages.remove(pos);
                let rid = removed.room_id;
                if let Some(att) = removed.attachment {
                    if att.managed {
                        to_remove = Some(att.disk_path);
                    }
                }
                storage::save_data(&guard)?;
                rid
            } else {
                return Err("消息不存在".into());
            }
        };
        if let Some(path) = to_remove {
            let _ = fs::remove_file(path);
        }
        self.broadcast_ws(
            "message_deleted",
            json!({ "id": message_id, "room_id": room_id }),
        );
        Ok(())
    }

    pub fn clear_room_messages(&self, room_id: &str) -> Result<(), String> {
        let mut to_remove = Vec::new();
        {
            let mut guard = self
                .data
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.messages.retain(|m| {
                if m.room_id == room_id {
                    if let Some(att) = &m.attachment {
                        if att.managed {
                            to_remove.push(att.disk_path.clone());
                        }
                    }
                    false
                } else {
                    true
                }
            });
            storage::save_data(&guard)?;
        }
        for path in to_remove {
            let _ = fs::remove_file(path);
        }
        self.broadcast_ws("room_cleared", json!({ "room_id": room_id }));
        Ok(())
    }

    pub fn list_messages(&self, room_id: &str) -> Vec<ChatMessage> {
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .messages
            .iter()
            .filter(|m| m.room_id == room_id)
            .map(|m| self.to_message_view(m))
            .collect()
    }

    pub fn find_attachment_with_room(&self, att_id: &str) -> Option<(String, PersistedAttachment)> {
        let guard = self
            .data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.messages.iter().find_map(|m| {
            m.attachment
                .as_ref()
                .filter(|a| a.id == att_id)
                .map(|a| (m.room_id.clone(), a.clone()))
        })
    }

    pub fn add_local_file_message(
        &self,
        room_id: &str,
        file_path: &str,
    ) -> Result<ChatMessage, String> {
        self.add_file_message_internal(room_id, file_path, false)
    }

    pub fn add_managed_file_message(
        &self,
        room_id: &str,
        file_path: &str,
    ) -> Result<ChatMessage, String> {
        self.add_file_message_internal(room_id, file_path, true)
    }

    fn add_file_message_internal(
        &self,
        room_id: &str,
        file_path: &str,
        managed: bool,
    ) -> Result<ChatMessage, String> {
        let src = Path::new(file_path.trim());
        let canonical =
            fs::canonicalize(src).map_err(|_| format!("文件不存在或无权读取: {file_path}"))?;
        let meta =
            fs::metadata(&canonical).map_err(|_| format!("无法读取文件信息: {file_path}"))?;
        if !meta.is_file() {
            return Err(
                "只能直接发送文件；如需分享整个文件夹请使用「共享文件夹」或「快传直链」".into(),
            );
        }
        let filename = canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let mime = guess_mime(&filename).to_string();
        let is_image = mime.starts_with("image/");
        let size = meta.len();
        let att = PersistedAttachment {
            id: format!("att_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            filename: filename.clone(),
            mime,
            size,
            size_label: format_size(size),
            is_image,
            disk_path: canonical.to_string_lossy().into_owned(),
            managed,
        };
        let kind = if is_image {
            MessageKind::Image
        } else {
            MessageKind::File
        };
        self.add_message(
            room_id,
            self.config().device_name,
            "127.0.0.1".into(),
            true,
            kind,
            String::new(),
            Some(att),
        )
    }

    pub fn save_uploaded_bytes(
        &self,
        room_id: &str,
        raw_filename: &str,
        bytes: &[u8],
        text: String,
    ) -> Result<ChatMessage, String> {
        let receive_dir = self.effective_receive_dir();
        let safe_name = crate::server::sanitize_filename(raw_filename);
        let mut dest_path = receive_dir.join(&safe_name);
        if dest_path.exists() {
            let p = Path::new(&safe_name);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("paste");
            let ext = p.extension().and_then(|e| e.to_str());
            for idx in 1..10000 {
                let candidate_name = match ext {
                    Some(e) => format!("{stem} ({idx}).{e}"),
                    None => format!("{stem} ({idx})"),
                };
                let cand = receive_dir.join(candidate_name);
                if !cand.exists() {
                    dest_path = cand;
                    break;
                }
            }
        }
        let part_path = receive_dir.join(format!(
            ".sideweave-paste-{}.part",
            uuid::Uuid::new_v4().simple()
        ));
        fs::write(&part_path, bytes).map_err(|e| format!("保存粘贴文件失败: {e}"))?;
        storage::replace_file_atomic(&part_path, &dest_path).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("保存粘贴文件失败: {e}")
        })?;
        let final_name = dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&safe_name)
            .to_string();
        let mime = guess_mime(&final_name).to_string();
        let is_image = mime.starts_with("image/");
        let size = bytes.len() as u64;
        let att = PersistedAttachment {
            id: format!("att_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            filename: final_name,
            mime,
            size,
            size_label: format_size(size),
            is_image,
            disk_path: dest_path.to_string_lossy().into_owned(),
            managed: true,
        };
        let kind = if is_image {
            MessageKind::Image
        } else {
            MessageKind::File
        };
        self.add_message(
            room_id,
            self.config().device_name,
            "127.0.0.1".into(),
            true,
            kind,
            text,
            Some(att),
        )
    }

    pub fn begin_chunked_upload(&self, room_id: &str, raw_filename: &str) -> Result<String, String> {
        let receive_dir = self.effective_receive_dir();
        fs::create_dir_all(&receive_dir).map_err(|e| format!("无法创建收件目录: {e}"))?;
        let upload_id = format!("up_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
        let safe_name = crate::server::sanitize_filename(raw_filename);
        let part_path = receive_dir.join(format!(".sideweave-chunk-{upload_id}.part"));
        fs::File::create(&part_path).map_err(|e| format!("无法创建临时上传文件: {e}"))?;
        let mut map = self
            .pending_uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.insert(
            upload_id.clone(),
            PendingUpload {
                room_id: room_id.to_string(),
                filename: safe_name,
                part_path,
                total_bytes: 0,
            },
        );
        Ok(upload_id)
    }

    pub fn append_chunked_upload(&self, upload_id: &str, chunk: &[u8]) -> Result<u64, String> {
        use std::io::Write;
        const MAX_CHUNKED_FILE_BYTES: u64 = 512 * 1024 * 1024; // 512 MB
        let mut map = self
            .pending_uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = map
            .get_mut(upload_id)
            .ok_or_else(|| "上传会话不存在或已过期".to_string())?;
        let next_total = entry.total_bytes.saturating_add(chunk.len() as u64);
        if next_total > MAX_CHUNKED_FILE_BYTES {
            return Err("文件超过 512MB，请使用「文件」按钮或「共享文件夹」发送".into());
        }
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&entry.part_path)
            .map_err(|e| format!("写入临时文件失败: {e}"))?;
        file.write_all(chunk)
            .map_err(|e| format!("写入上传分片失败: {e}"))?;
        entry.total_bytes = next_total;
        Ok(next_total)
    }

    pub fn finish_chunked_upload(
        &self,
        upload_id: &str,
        text: String,
    ) -> Result<ChatMessage, String> {
        let entry = self
            .pending_uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(upload_id)
            .ok_or_else(|| "上传会话不存在或已完成".to_string())?;
        if entry.total_bytes == 0 {
            let _ = fs::remove_file(&entry.part_path);
            return Err("上传的文件内容为空".into());
        }
        let receive_dir = self.effective_receive_dir();
        let mut dest_path = receive_dir.join(&entry.filename);
        if dest_path.exists() {
            let p = Path::new(&entry.filename);
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
            let ext = p.extension().and_then(|e| e.to_str());
            for idx in 1..10000 {
                let candidate_name = match ext {
                    Some(e) => format!("{stem} ({idx}).{e}"),
                    None => format!("{stem} ({idx})"),
                };
                let cand = receive_dir.join(candidate_name);
                if !cand.exists() {
                    dest_path = cand;
                    break;
                }
            }
        }
        storage::replace_file_atomic(&entry.part_path, &dest_path).map_err(|e| {
            let _ = fs::remove_file(&entry.part_path);
            format!("保存上传文件失败: {e}")
        })?;
        let final_name = dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&entry.filename)
            .to_string();
        let mime = guess_mime(&final_name).to_string();
        let is_image = mime.starts_with("image/");
        let att = PersistedAttachment {
            id: format!("att_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]),
            filename: final_name,
            mime,
            size: entry.total_bytes,
            size_label: format_size(entry.total_bytes),
            is_image,
            disk_path: dest_path.to_string_lossy().into_owned(),
            managed: true,
        };
        let kind = if is_image {
            MessageKind::Image
        } else {
            MessageKind::File
        };
        self.add_message(
            &entry.room_id,
            self.config().device_name,
            "127.0.0.1".into(),
            true,
            kind,
            text,
            Some(att),
        )
    }

    pub fn abort_chunked_upload(&self, upload_id: &str) {
        if let Some(entry) = self
            .pending_uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(upload_id)
        {
            let _ = fs::remove_file(&entry.part_path);
        }
    }

    fn to_message_view(&self, m: &StoredMessage) -> ChatMessage {
        let attachment = m.attachment.as_ref().map(|att| AttachmentView {
            id: att.id.clone(),
            filename: att.filename.clone(),
            mime: att.mime.clone(),
            size: att.size,
            size_label: att.size_label.clone(),
            is_image: att.is_image,
            url: format!("/api/attachments/{}", att.id),
            local_exists: Path::new(&att.disk_path).is_file(),
        });
        ChatMessage {
            id: m.id.clone(),
            room_id: m.room_id.clone(),
            sender_name: m.sender_name.clone(),
            sender_ip: m.sender_ip.clone(),
            from_host: m.from_host,
            kind: m.kind,
            text: m.text.clone(),
            attachment,
            created_at_ms: m.created_at_ms,
            time_label: m.time_label.clone(),
        }
    }

    // ---------------- Folder Mounts ----------------

    pub fn list_mounts(&self) -> Vec<FolderMount> {
        self.data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mounts
            .clone()
    }

    pub fn get_mount(&self, id: &str) -> Option<FolderMount> {
        self.data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mounts
            .iter()
            .find(|m| m.id == id)
            .cloned()
    }

    pub fn upsert_mount(&self, mut mount: FolderMount) -> Result<FolderMount, String> {
        let raw_root = mount.root_path.trim();
        if raw_root.is_empty() {
            return Err("请选择有效的本地文件夹".into());
        }
        let canonical =
            fs::canonicalize(raw_root).map_err(|_| format!("目录不存在或无权访问: {raw_root}"))?;
        if !canonical.is_dir() {
            return Err("所选路径不是文件夹".into());
        }
        mount.root_path = canonical.to_string_lossy().into_owned();
        mount.name = mount.name.trim().to_string();
        if mount.name.is_empty() {
            mount.name = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("共享目录")
                .to_string();
        }
        if !mount.allow_read && !mount.allow_upload {
            return Err("请至少勾选「允许浏览下载」或「允许上传」之一".into());
        }
        mount.max_upload_mb = mount.max_upload_mb.clamp(1, 4096);
        let default_perm = default_mount_permission(&mount);
        let mut cleaned_perms: BTreeMap<String, FolderPermission> = BTreeMap::new();
        for (k, v) in std::mem::take(&mut mount.user_permissions) {
            let trimmed = k.trim().to_ascii_lowercase();
            if !trimmed.is_empty() && v != FolderPermission::None {
                cleaned_perms.insert(trimmed, v);
            }
        }
        let cleaned_allowed = clean_user_list(mount.allowed_users);
        if cleaned_perms.is_empty() && !cleaned_allowed.is_empty() {
            if default_perm != FolderPermission::None {
                for u in &cleaned_allowed {
                    cleaned_perms.insert(u.to_ascii_lowercase(), default_perm);
                }
            }
        }
        let restricted = mount.restrict_users || !cleaned_perms.is_empty() || !cleaned_allowed.is_empty();
        mount.restrict_users = restricted;
        if restricted {
            mount.user_permissions = cleaned_perms;
            mount.allowed_users = mount.user_permissions.keys().cloned().collect();
        } else {
            mount.user_permissions = BTreeMap::new();
            mount.allowed_users = Vec::new();
        }
        if mount.id.trim().is_empty() {
            mount.id = format!("dir_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        }

        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = guard.mounts.iter_mut().find(|m| m.id == mount.id) {
            *existing = mount.clone();
        } else {
            guard.mounts.push(mount.clone());
        }
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("mounts_updated", json!({}));
        Ok(mount)
    }

    pub fn delete_mount(&self, id: &str) -> Result<(), String> {
        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = guard.mounts.len();
        guard.mounts.retain(|m| m.id != id);
        if guard.mounts.len() == before {
            return Err("共享文件夹不存在".into());
        }
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("mounts_updated", json!({}));
        Ok(())
    }

    // ---------------- Quick Shares ----------------

    pub fn list_shares(&self) -> Vec<QuickShare> {
        self.data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shares
            .clone()
    }

    pub fn find_share_by_code(&self, code: &str) -> Option<QuickShare> {
        self.data
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .shares
            .iter()
            .find(|s| s.code.eq_ignore_ascii_case(code) || s.id == code)
            .cloned()
    }

    pub fn upsert_share(&self, mut share: QuickShare) -> Result<QuickShare, String> {
        let raw_target = share.target_path.trim();
        if raw_target.is_empty() {
            return Err("请选择要分享的文件或文件夹".into());
        }
        let canonical = fs::canonicalize(raw_target)
            .map_err(|_| format!("目标不存在或无权访问: {raw_target}"))?;
        let meta =
            fs::metadata(&canonical).map_err(|_| format!("无法读取目标信息: {raw_target}"))?;
        share.target_path = canonical.to_string_lossy().into_owned();
        share.is_dir = meta.is_dir();

        share.name = share.name.trim().to_string();
        if share.name.is_empty() {
            share.name = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("分享文件")
                .to_string();
        }
        if share.id.trim().is_empty() {
            share.id = format!("sh_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        }
        share.code = sanitize_share_code(&share.code);
        if share.code.is_empty() {
            share.code = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
        }
        share.passcode = share.passcode.trim().chars().take(32).collect();
        if share.created_at_label.is_empty() {
            share.created_at_label = Local::now().format("%Y-%m-%d %H:%M").to_string();
        }

        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dup = guard
            .shares
            .iter()
            .any(|s| s.id != share.id && s.code.eq_ignore_ascii_case(&share.code));
        if dup {
            return Err(format!("短码「{}」已被其他分享占用，请换一个", share.code));
        }
        if let Some(existing) = guard.shares.iter_mut().find(|s| s.id == share.id) {
            share.download_count = existing.download_count;
            *existing = share.clone();
        } else {
            guard.shares.push(share.clone());
        }
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("shares_updated", json!({}));
        Ok(share)
    }

    pub fn delete_share(&self, id: &str) -> Result<(), String> {
        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = guard.shares.len();
        guard.shares.retain(|s| s.id != id);
        if guard.shares.len() == before {
            return Err("分享记录不存在".into());
        }
        storage::save_data(&guard)?;
        drop(guard);
        self.broadcast_ws("shares_updated", json!({}));
        Ok(())
    }

    pub fn increment_share_download(&self, share_id: &str) -> Result<(), (u16, String)> {
        let mut guard = self
            .data
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(share) = guard.shares.iter_mut().find(|s| s.id == share_id) else {
            return Err((404, "分享不存在".into()));
        };
        if let Some(max) = share.max_downloads {
            if share.download_count >= max {
                return Err((410, "该分享链接已达到最大下载次数限制".into()));
            }
        }
        share.download_count = share.download_count.saturating_add(1);
        let _ = storage::save_data(&guard);
        drop(guard);
        self.broadcast_ws("shares_updated", json!({}));
        Ok(())
    }

    // ---------------- Snapshot ----------------

    pub fn compute_urls(
        &self,
    ) -> (
        String,
        String,
        String,
        String,
        Vec<crate::models::NetworkInterfaceInfo>,
    ) {
        let cfg = self.config();
        let port = self.running_port();
        let interfaces = network::list_network_interfaces();
        let lan_ip = network::select_lan_ip(&interfaces, &cfg.preferred_lan_ip).unwrap_or_default();
        let local_url = format!("http://127.0.0.1:{port}");
        let use_https = cfg.https_enabled && (self.tls_is_active() || !self.is_running());
        let scheme = if use_https { "https" } else { "http" };
        let lan_url = if lan_ip.is_empty() {
            format!("{scheme}://127.0.0.1:{port}")
        } else {
            format!("{scheme}://{lan_ip}:{port}")
        };
        let qr_connect_url = if cfg.auth_mode == AuthMode::Quick
            && !cfg.access_pin.trim().is_empty()
            && cfg.include_pin_in_qr
        {
            format!("{lan_url}/?pin={}", url_encode_query(&cfg.access_pin))
        } else {
            lan_url.clone()
        };
        (lan_ip, lan_url, qr_connect_url, local_url, interfaces)
    }

    pub fn snapshot(&self, requested_room_id: Option<&str>) -> SnapshotView {
        let cfg = self.config();
        let (lan_ip, lan_url, qr_connect_url, local_url, interfaces) = self.compute_urls();
        let rooms = self.list_rooms_for(None);
        let active_room_id = requested_room_id
            .filter(|id| rooms.iter().any(|r| r.id == *id))
            .map(str::to_string)
            .unwrap_or_else(|| ChatRoom::DEFAULT_ID.to_string());
        let messages = self.list_messages(&active_room_id);

        let pin_suffix = if cfg.auth_mode == AuthMode::Quick
            && !cfg.access_pin.trim().is_empty()
            && cfg.include_pin_in_qr
        {
            format!("?pin={}", url_encode_query(&cfg.access_pin))
        } else {
            String::new()
        };

        let mounts: Vec<FolderMountView> = self
            .list_mounts()
            .into_iter()
            .map(|m| {
                let url = format!("{lan_url}/{pin_suffix}#folder/{}", m.id);
                let restricted = mount_is_restricted(&m);
                FolderMountView {
                    id: m.id,
                    name: m.name,
                    root_path: m.root_path,
                    allow_read: m.allow_read,
                    allow_upload: m.allow_upload,
                    max_upload_mb: m.max_upload_mb,
                    enabled: m.enabled,
                    restrict_users: restricted,
                    allowed_users: m.allowed_users,
                    user_permissions: m.user_permissions,
                    lan_url: url,
                }
            })
            .collect();

        let shares: Vec<QuickShareView> = self
            .list_shares()
            .into_iter()
            .map(|s| {
                let suffix = if s.is_dir {
                    format!("/s/{}/", s.code)
                } else {
                    format!("/s/{}", s.code)
                };
                QuickShareView {
                    id: s.id,
                    code: s.code,
                    name: s.name,
                    target_path: s.target_path,
                    is_dir: s.is_dir,
                    has_passcode: !s.passcode.is_empty(),
                    passcode: s.passcode,
                    expires_at_ms: s.expires_at_ms,
                    max_downloads: s.max_downloads,
                    download_count: s.download_count,
                    enabled: s.enabled,
                    created_at_label: s.created_at_label,
                    lan_url: format!("{lan_url}{suffix}"),
                    local_url: format!("{local_url}{suffix}"),
                }
            })
            .collect();

        let users = self.list_users();
        let tls_rt = self.tls_runtime();
        let port = self.running_port();
        let host_for_http = if lan_ip.is_empty() {
            "127.0.0.1"
        } else {
            lan_ip.as_str()
        };
        let ca_path_display = if tls_rt.ca_cert_path.as_os_str().is_empty() {
            storage::tls_dir().join("ca.crt")
        } else {
            tls_rt.ca_cert_path
        };
        let tls = TlsInfoView {
            enabled: cfg.https_enabled,
            active: self.is_running() && tls_rt.active,
            using_custom: tls_rt.using_custom,
            ca_cert_path: ca_path_display.to_string_lossy().into_owned(),
            cert_guide_url: format!("http://{host_for_http}:{port}/cert"),
            ca_download_url: format!("http://{host_for_http}:{port}/ca.crt"),
            san_ips: tls_rt.san_ips,
            fingerprint_sha256: tls_rt.fingerprint_sha256,
            last_error: tls_rt.last_error,
        };

        let online_clients = self.list_online_clients();
        let external_online_count = self.external_online_count();
        let room_members = self.room_members_status(&active_room_id);

        SnapshotView {
            running: self.is_running(),
            port,
            lan_ip,
            lan_url,
            qr_connect_url,
            local_url,
            online_peers: self.online_peer_count(),
            external_online_count,
            online_clients,
            room_members,
            config: cfg,
            tls,
            interfaces,
            rooms,
            active_room_id,
            messages,
            mounts,
            shares,
            users,
            effective_receive_dir: self.effective_receive_dir().to_string_lossy().into_owned(),
        }
    }
}

pub fn hub() -> &'static Arc<HubState> {
    static HUB: OnceLock<Arc<HubState>> = OnceLock::new();
    HUB.get_or_init(|| Arc::new(HubState::new()))
}

fn validate_username(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if !(2..=32).contains(&trimmed.len())
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err("用户名需为 2-32 位字母、数字、下划线、点或连字符".into());
    }
    Ok(trimmed.to_string())
}

fn room_is_restricted(room: &ChatRoom) -> bool {
    room.restrict_users || !room.allowed_users.is_empty()
}

fn mount_is_restricted(mount: &FolderMount) -> bool {
    mount.restrict_users || !mount.user_permissions.is_empty() || !mount.allowed_users.is_empty()
}

fn default_mount_permission(mount: &FolderMount) -> FolderPermission {
    if mount.allow_upload {
        FolderPermission::ReadWrite
    } else if mount.allow_read {
        FolderPermission::Read
    } else {
        FolderPermission::None
    }
}

fn clean_user_list(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let t = item.trim();
        if !t.is_empty() && !out.iter().any(|x: &String| x.eq_ignore_ascii_case(t)) {
            out.push(t.to_string());
        }
    }
    out
}

fn hash_password(password: &str) -> String {
    let salt = uuid::Uuid::new_v4().simple().to_string();
    let digest = derive_salted_sha256(&salt, password);
    format!("s256${salt}${digest}")
}

fn verify_password(stored: &str, password: &str) -> bool {
    let mut parts = stored.split('$');
    if parts.next() != Some("s256") {
        return false;
    }
    let Some(salt) = parts.next() else {
        return false;
    };
    let Some(expected) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    let actual = derive_salted_sha256(salt, password);
    constant_time_eq(&actual, expected)
}

fn derive_salted_sha256(salt: &str, password: &str) -> String {
    let mut buf = Sha256::digest(format!("{salt}:{password}").as_bytes());
    for _ in 1..HASH_ROUNDS {
        let mut h = Sha256::new();
        h.update(buf);
        h.update(salt.as_bytes());
        buf = h.finalize();
    }
    hex_encode(&buf)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut diff = ab.len() ^ bb.len();
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn sanitize_share_code(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/');
    let stripped = trimmed
        .strip_prefix("s/")
        .or_else(|| trimmed.strip_prefix("S/"))
        .unwrap_or(trimmed);
    stripped
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect()
}

pub fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for byte in s.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

pub fn guess_mime(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "pdf" => "application/pdf",
        "txt" | "log" | "md" | "rs" | "ts" | "js" | "vue" | "py" | "toml" | "yaml" | "yml"
        | "ini" | "csv" => "text/plain; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}
