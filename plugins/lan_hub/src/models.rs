use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    Ethernet,
    Wifi,
    Hotspot,
    MeshVpn,
    Virtual,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkInterfaceInfo {
    pub name: String,
    pub description: String,
    pub ip: String,
    pub prefix_len: u8,
    pub has_gateway: bool,
    pub kind: AdapterKind,
    pub score: i32,
    pub recommended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    Quick,
    Account,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FolderPermission {
    #[default]
    None,
    Read,
    ReadWrite,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub port: u16,
    pub preferred_lan_ip: String,
    pub device_name: String,
    pub auth_mode: AuthMode,
    pub access_pin: String,
    pub include_pin_in_qr: bool,
    pub https_enabled: bool,
    pub tls_cert_path: String,
    pub tls_key_path: String,
    pub receive_dir: String,
    pub auto_start_on_open: bool,
    pub notify_on_message: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: 12026,
            preferred_lan_ip: String::new(),
            device_name: "本机电脑".into(),
            auth_mode: AuthMode::Quick,
            access_pin: String::new(),
            include_pin_in_qr: true,
            https_enabled: true,
            tls_cert_path: String::new(),
            tls_key_path: String::new(),
            receive_dir: String::new(),
            auto_start_on_open: true,
            notify_on_message: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UserAccount {
    pub username: String,
    pub display_name: String,
    pub password_hash: String,
    pub enabled: bool,
    pub created_at_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserView {
    pub username: String,
    pub display_name: String,
    pub enabled: bool,
    pub created_at_label: String,
    pub active_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatRoom {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub restrict_users: bool,
    pub allowed_users: Vec<String>,
    pub created_at_ms: i64,
}

impl Default for ChatRoom {
    fn default() -> Self {
        Self {
            id: Self::DEFAULT_ID.into(),
            name: "随手传".into(),
            is_default: true,
            restrict_users: false,
            allowed_users: Vec::new(),
            created_at_ms: 0,
        }
    }
}

impl ChatRoom {
    pub const DEFAULT_ID: &'static str = "default";

    pub fn default_room() -> Self {
        Self {
            id: Self::DEFAULT_ID.into(),
            name: "随手传".into(),
            is_default: true,
            restrict_users: false,
            allowed_users: Vec::new(),
            created_at_ms: chrono::Local::now().timestamp_millis(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    #[default]
    Text,
    Image,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedAttachment {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: u64,
    pub size_label: String,
    pub is_image: bool,
    pub disk_path: String,
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub room_id: String,
    pub sender_name: String,
    pub sender_ip: String,
    pub from_host: bool,
    pub kind: MessageKind,
    pub text: String,
    pub attachment: Option<AttachmentView>,
    pub created_at_ms: i64,
    pub time_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentView {
    pub id: String,
    pub filename: String,
    pub mime: String,
    pub size: u64,
    pub size_label: String,
    pub is_image: bool,
    pub url: String,
    pub local_exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: String,
    pub room_id: String,
    pub sender_name: String,
    pub sender_ip: String,
    pub from_host: bool,
    pub kind: MessageKind,
    pub text: String,
    pub attachment: Option<PersistedAttachment>,
    pub created_at_ms: i64,
    pub time_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderMount {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub allow_read: bool,
    pub allow_upload: bool,
    pub max_upload_mb: u32,
    pub enabled: bool,
    pub restrict_users: bool,
    pub allowed_users: Vec<String>,
    pub user_permissions: BTreeMap<String, FolderPermission>,
}

impl Default for FolderMount {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            root_path: String::new(),
            allow_read: true,
            allow_upload: false,
            max_upload_mb: 1024,
            enabled: true,
            restrict_users: false,
            allowed_users: Vec::new(),
            user_permissions: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderMountView {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub allow_read: bool,
    pub allow_upload: bool,
    pub max_upload_mb: u32,
    pub enabled: bool,
    pub restrict_users: bool,
    pub allowed_users: Vec<String>,
    pub user_permissions: BTreeMap<String, FolderPermission>,
    pub lan_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QuickShare {
    pub id: String,
    pub code: String,
    pub name: String,
    pub target_path: String,
    pub is_dir: bool,
    pub passcode: String,
    pub expires_at_ms: Option<i64>,
    pub max_downloads: Option<u64>,
    pub download_count: u64,
    pub enabled: bool,
    pub created_at_label: String,
}

impl Default for QuickShare {
    fn default() -> Self {
        Self {
            id: String::new(),
            code: String::new(),
            name: String::new(),
            target_path: String::new(),
            is_dir: false,
            passcode: String::new(),
            expires_at_ms: None,
            max_downloads: None,
            download_count: 0,
            enabled: true,
            created_at_label: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickShareView {
    pub id: String,
    pub code: String,
    pub name: String,
    pub target_path: String,
    pub is_dir: bool,
    pub has_passcode: bool,
    pub passcode: String,
    pub expires_at_ms: Option<i64>,
    pub max_downloads: Option<u64>,
    pub download_count: u64,
    pub enabled: bool,
    pub created_at_label: String,
    pub lan_url: String,
    pub local_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomSummary {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub restrict_users: bool,
    pub allowed_users: Vec<String>,
    pub message_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnlinePeerInfo {
    pub conn_id: String,
    pub username: Option<String>,
    pub display_name: String,
    pub ip: String,
    pub is_host: bool,
    pub active_room_id: String,
    pub connected_at_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomMemberStatus {
    pub key: String,
    pub username: Option<String>,
    pub display_name: String,
    pub is_host: bool,
    pub online: bool,
    pub in_room: bool,
    pub ips: Vec<String>,
    pub device_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TlsInfoView {
    pub enabled: bool,
    pub active: bool,
    pub using_custom: bool,
    pub ca_cert_path: String,
    pub cert_guide_url: String,
    pub ca_download_url: String,
    pub san_ips: Vec<String>,
    pub fingerprint_sha256: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotView {
    pub running: bool,
    pub port: u16,
    pub lan_ip: String,
    pub lan_url: String,
    pub qr_connect_url: String,
    pub local_url: String,
    pub online_peers: usize,
    pub external_online_count: usize,
    pub online_clients: Vec<OnlinePeerInfo>,
    pub room_members: Vec<RoomMemberStatus>,
    pub config: ServerConfig,
    pub tls: TlsInfoView,
    pub interfaces: Vec<NetworkInterfaceInfo>,
    pub rooms: Vec<RoomSummary>,
    pub active_room_id: String,
    pub messages: Vec<ChatMessage>,
    pub mounts: Vec<FolderMountView>,
    pub shares: Vec<QuickShareView>,
    pub users: Vec<UserView>,
    pub effective_receive_dir: String,
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
