use crate::models::{ChatRoom, FolderMount, QuickShare, ServerConfig, StoredMessage, UserAccount};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

const ENVELOPE_ALG: &str = "aes-256-gcm+dpapi";
const ENVELOPE_AAD: &[u8] = b"sideweave.lan_hub.state.v1";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PersistedData {
    pub config: ServerConfig,
    pub rooms: Vec<ChatRoom>,
    pub messages: Vec<StoredMessage>,
    pub mounts: Vec<FolderMount>,
    pub shares: Vec<QuickShare>,
    pub users: Vec<UserAccount>,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedEnvelope {
    v: u8,
    alg: String,
    nonce: String,
    ciphertext: String,
}

pub fn plugin_data_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = test_data_dir_override() {
        return dir;
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        PathBuf::from(appdata)
            .join("com.agiletiles.app")
            .join("plugin-data")
            .join("lan_hub_v2")
    } else {
        PathBuf::from(".agile-data")
            .join("plugin-data")
            .join("lan_hub_v2")
    }
}

pub fn default_receive_dir() -> PathBuf {
    plugin_data_dir().join("received")
}

pub fn tls_dir() -> PathBuf {
    plugin_data_dir().join("tls")
}

pub fn data_file_path() -> PathBuf {
    plugin_data_dir().join("state.json")
}

pub fn state_key_file_path() -> PathBuf {
    plugin_data_dir().join("state.key")
}

#[cfg(test)]
static TEST_DATA_DIR_GLOBAL: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
fn test_data_dir_override() -> Option<PathBuf> {
    TEST_DATA_DIR_GLOBAL
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
pub fn acquire_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
pub fn set_test_data_dir(dir: Option<PathBuf>) {
    *TEST_DATA_DIR_GLOBAL
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
}

pub fn load_data() -> PersistedData {
    let path = data_file_path();
    let mut migrated_from_plaintext = false;
    let mut data: PersistedData = match fs::read_to_string(&path) {
        Ok(text) => {
            if let Ok(env) = serde_json::from_str::<EncryptedEnvelope>(&text) {
                if env.alg == ENVELOPE_ALG {
                    decrypt_envelope(&env).unwrap_or_default()
                } else {
                    PersistedData::default()
                }
            } else if let Ok(legacy) = serde_json::from_str::<PersistedData>(&text) {
                migrated_from_plaintext = true;
                legacy
            } else {
                PersistedData::default()
            }
        }
        Err(_) => PersistedData::default(),
    };

    if !(1024..=65535).contains(&data.config.port) {
        data.config.port = 12026;
    }
    if data.config.device_name.trim().is_empty() {
        data.config.device_name = "本机电脑".into();
    }
    if !data.rooms.iter().any(|r| r.id == ChatRoom::DEFAULT_ID) {
        data.rooms.insert(0, ChatRoom::default_room());
    }
    if migrated_from_plaintext {
        let _ = save_data(&data);
    }
    data
}

pub fn save_data(data: &PersistedData) -> Result<(), String> {
    let plaintext =
        serde_json::to_vec(data).map_err(|error| format!("序列化本地数据失败: {error}"))?;
    let envelope = encrypt_bytes(&plaintext)?;
    save_json_atomic(&data_file_path(), &envelope)
}

pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建数据目录 {}: {error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("序列化配置失败: {error}"))?;
    save_bytes_atomic(path, text.as_bytes())
}

fn save_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建数据目录 {}: {error}", parent.display()))?;
    }
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("state.json");
    let tmp = path.with_file_name(format!("{file_name}.{}.{seq}.tmp", std::process::id()));
    fs::write(&tmp, bytes).map_err(|error| format!("写入临时文件失败: {error}"))?;
    replace_file_atomic(&tmp, path).map_err(|error| {
        let _ = fs::remove_file(&tmp);
        format!("原子保存文件 {} 失败: {error}", path.display())
    })
}

// ---------------- AES-256-GCM + Windows DPAPI ----------------

fn load_or_create_dek() -> Result<[u8; 32], String> {
    let key_path = state_key_file_path();
    if let Ok(protected) = fs::read(&key_path) {
        if !protected.is_empty() {
            let raw = dpapi_unprotect(&protected)?;
            if raw.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&raw);
                return Ok(key);
            }
        }
    }

    let rng = SystemRandom::new();
    let mut key = [0u8; 32];
    rng.fill(&mut key)
        .map_err(|_| "生成本地加密密钥失败".to_string())?;
    let protected = dpapi_protect(&key)?;
    save_bytes_atomic(&key_path, &protected)?;
    Ok(key)
}

fn encrypt_bytes(plaintext: &[u8]) -> Result<EncryptedEnvelope, String> {
    let key = load_or_create_dek()?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "初始化 AES-256-GCM 失败")?;
    let rng = SystemRandom::new();
    let mut nonce_bytes = [0u8; 12];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| "生成加密随机向量失败".to_string())?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: ENVELOPE_AAD,
            },
        )
        .map_err(|_| "AES-256-GCM 加密本地数据失败".to_string())?;
    Ok(EncryptedEnvelope {
        v: 1,
        alg: ENVELOPE_ALG.to_string(),
        nonce: BASE64.encode(nonce_bytes),
        ciphertext: BASE64.encode(ciphertext),
    })
}

fn decrypt_envelope(env: &EncryptedEnvelope) -> Result<PersistedData, String> {
    let key = load_or_create_dek()?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "初始化 AES-256-GCM 失败")?;
    let nonce_vec = BASE64
        .decode(env.nonce.as_bytes())
        .map_err(|_| "加密向量格式无效".to_string())?;
    if nonce_vec.len() != 12 {
        return Err("加密向量长度无效".into());
    }
    let ct = BASE64
        .decode(env.ciphertext.as_bytes())
        .map_err(|_| "密文格式无效".to_string())?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(&nonce_vec),
            Payload {
                msg: &ct,
                aad: ENVELOPE_AAD,
            },
        )
        .map_err(|_| "解密本地状态失败（密钥不匹配或文件被篡改）".to_string())?;
    serde_json::from_slice(&plaintext).map_err(|e| format!("解析解密后的状态失败: {e}"))
}

#[cfg(windows)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plain.len()).map_err(|_| "密钥长度超出范围")?,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(format!(
            "Windows DPAPI 加密密钥失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(windows)]
fn dpapi_unprotect(protected: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(protected.len()).map_err(|_| "密文密钥长度超出范围")?,
        pbData: protected.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(format!(
            "Windows DPAPI 解密密钥失败: {}",
            std::io::Error::last_os_error()
        ));
    }
    let slice = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    let result = slice.to_vec();
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(not(windows))]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn dpapi_unprotect(protected: &[u8]) -> Result<Vec<u8>, String> {
    Ok(protected.to_vec())
}

pub fn replace_file_atomic(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_wide: Vec<u16> = tmp
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_wide: Vec<u16> = dest
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let ok = unsafe {
            MoveFileExW(
                src_wide.as_ptr(),
                dst_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, dest)
    }
}
