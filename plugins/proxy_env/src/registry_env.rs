use serde::{Deserialize, Serialize};

pub const ENV_HTTP_PROXY: &str = "HTTP_PROXY";
pub const ENV_HTTPS_PROXY: &str = "HTTPS_PROXY";
pub const ENV_ALL_PROXY: &str = "ALL_PROXY";
pub const ENV_NO_PROXY: &str = "NO_PROXY";

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ProxyEnvValues {
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
    pub present_keys: Vec<String>,
}

impl ProxyEnvValues {
    pub fn has_any_proxy(&self) -> bool {
        !self.http_proxy.trim().is_empty()
            || !self.https_proxy.trim().is_empty()
            || !self.all_proxy.trim().is_empty()
    }

    pub fn primary_endpoint(&self) -> Option<&str> {
        [
            self.http_proxy.trim(),
            self.https_proxy.trim(),
            self.all_proxy.trim(),
        ]
        .into_iter()
        .find(|value| !value.is_empty())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct SystemProxyInfo {
    pub enabled: bool,
    pub raw_server: String,
    pub raw_override: String,
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct EnvWriteReport {
    pub broadcast_ok: bool,
    pub updated_keys: Vec<String>,
    pub removed_keys: Vec<String>,
}

pub fn normalize_scheme(raw: &str, default_scheme: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("{default_scheme}://{trimmed}")
    }
}

pub fn convert_wininet_override_to_no_proxy(raw_override: &str) -> String {
    let mut entries: Vec<String> = Vec::new();
    let mut has_local = false;

    for token in raw_override.split([';', ',']) {
        let item = token.trim();
        if item.is_empty() {
            continue;
        }
        if item.eq_ignore_ascii_case("<local>") {
            has_local = true;
            continue;
        }
        let converted = if let Some(prefix) = item.strip_suffix(".*") {
            let octets: Vec<&str> = prefix.split('.').collect();
            match octets.len() {
                1 if octets[0].parse::<u8>().is_ok() => format!("{}.0.0.0/8", octets[0]),
                2 if octets.iter().all(|part| part.parse::<u8>().is_ok()) => {
                    format!("{}.{}.0.0/16", octets[0], octets[1])
                }
                3 if octets.iter().all(|part| part.parse::<u8>().is_ok()) => {
                    format!("{}.{}.{}.0/24", octets[0], octets[1], octets[2])
                }
                _ => item.to_string(),
            }
        } else if let Some(suffix) = item.strip_prefix("*.") {
            format!(".{suffix}")
        } else {
            item.to_string()
        };

        if !entries
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&converted))
        {
            entries.push(converted);
        }
    }

    if has_local {
        for fallback in ["localhost", "127.0.0.1", "::1"] {
            if !entries
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(fallback))
            {
                entries.push(fallback.to_string());
            }
        }
    }

    entries.join(",")
}

pub fn parse_wininet_proxy(enabled: bool, server: &str, override_str: &str) -> SystemProxyInfo {
    let raw_server = server.trim().to_string();
    let raw_override = override_str.trim().to_string();
    let mut http_proxy = String::new();
    let mut https_proxy = String::new();
    let mut all_proxy = String::new();

    if !raw_server.is_empty() {
        if raw_server.contains('=') {
            for part in raw_server.split(';') {
                let Some((proto, addr)) = part.split_once('=') else {
                    continue;
                };
                let proto = proto.trim().to_ascii_lowercase();
                let addr = addr.trim();
                if addr.is_empty() {
                    continue;
                }
                match proto.as_str() {
                    "http" => http_proxy = normalize_scheme(addr, "http"),
                    "https" => https_proxy = normalize_scheme(addr, "http"),
                    "socks" | "socks5" => all_proxy = normalize_scheme(addr, "socks5"),
                    _ => {}
                }
            }
            if https_proxy.is_empty() && !http_proxy.is_empty() {
                https_proxy = http_proxy.clone();
            }
            if all_proxy.is_empty() {
                if !http_proxy.is_empty() {
                    all_proxy = http_proxy.clone();
                } else if !https_proxy.is_empty() {
                    all_proxy = https_proxy.clone();
                }
            }
        } else {
            let normalized = normalize_scheme(&raw_server, "http");
            http_proxy = normalized.clone();
            https_proxy = normalized.clone();
            all_proxy = normalized;
        }
    }

    let no_proxy = convert_wininet_override_to_no_proxy(&raw_override);

    SystemProxyInfo {
        enabled,
        raw_server,
        raw_override,
        http_proxy,
        https_proxy,
        all_proxy,
        no_proxy,
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_DWORD,
        REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyW, RegDeleteValueW,
        RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    const ENV_SUBKEY: &str = "Environment";
    const WININET_SUBKEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn to_wide(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn decode_wide_bytes(bytes: &[u8]) -> String {
        let mut units = Vec::with_capacity(bytes.len() / 2);
        for chunk in bytes.chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        while units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    }

    fn enumerate_env_entries(hkey: HKEY) -> Result<Vec<(String, String)>, String> {
        let mut entries = Vec::new();
        let mut index: u32 = 0;

        loop {
            let mut name_buf = vec![0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let mut value_type: REG_VALUE_TYPE = 0;
            let mut data_len: u32 = 0;

            let probe_status = unsafe {
                RegEnumValueW(
                    hkey,
                    index,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    &mut value_type,
                    null_mut(),
                    &mut data_len,
                )
            };

            if probe_status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if probe_status != ERROR_SUCCESS && probe_status != ERROR_MORE_DATA {
                return Err(format!("枚举用户环境变量失败（错误码 {probe_status}）"));
            }

            let mut actual_name_buf = vec![0u16; (name_len as usize).saturating_add(16).max(256)];
            let mut actual_name_len = actual_name_buf.len() as u32;
            let mut data_buf = vec![0u8; (data_len as usize).max(2)];
            let mut actual_data_len = data_buf.len() as u32;

            let status = unsafe {
                RegEnumValueW(
                    hkey,
                    index,
                    actual_name_buf.as_mut_ptr(),
                    &mut actual_name_len,
                    null_mut(),
                    &mut value_type,
                    data_buf.as_mut_ptr(),
                    &mut actual_data_len,
                )
            };

            index += 1;
            if status != ERROR_SUCCESS {
                continue;
            }

            let name = String::from_utf16_lossy(&actual_name_buf[..actual_name_len as usize]);
            if value_type == REG_SZ || value_type == REG_EXPAND_SZ {
                let value = decode_wide_bytes(&data_buf[..actual_data_len as usize]);
                entries.push((name, value));
            }
        }

        Ok(entries)
    }

    pub fn read_user_proxy_env() -> Result<ProxyEnvValues, String> {
        let subkey = to_wide(ENV_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(ProxyEnvValues::default());
        }
        if status != ERROR_SUCCESS {
            return Err(format!("无法读取 HKCU\\Environment（错误码 {status}）"));
        }
        let guard = RegKeyGuard(hkey);
        let entries = enumerate_env_entries(guard.0)?;

        let mut result = ProxyEnvValues::default();
        let mut http_exact = false;
        let mut https_exact = false;
        let mut all_exact = false;
        let mut no_exact = false;

        for (name, value) in entries {
            let upper = name.to_ascii_uppercase();
            match upper.as_str() {
                ENV_HTTP_PROXY => {
                    result.present_keys.push(name.clone());
                    if !http_exact || name == ENV_HTTP_PROXY {
                        result.http_proxy = value;
                        http_exact = name == ENV_HTTP_PROXY;
                    }
                }
                ENV_HTTPS_PROXY => {
                    result.present_keys.push(name.clone());
                    if !https_exact || name == ENV_HTTPS_PROXY {
                        result.https_proxy = value;
                        https_exact = name == ENV_HTTPS_PROXY;
                    }
                }
                ENV_ALL_PROXY => {
                    result.present_keys.push(name.clone());
                    if !all_exact || name == ENV_ALL_PROXY {
                        result.all_proxy = value;
                        all_exact = name == ENV_ALL_PROXY;
                    }
                }
                ENV_NO_PROXY => {
                    result.present_keys.push(name.clone());
                    if !no_exact || name == ENV_NO_PROXY {
                        result.no_proxy = value;
                        no_exact = name == ENV_NO_PROXY;
                    }
                }
                _ => {}
            }
        }
        result.present_keys.sort();
        Ok(result)
    }

    fn delete_case_insensitive_keys(
        hkey: HKEY,
        existing: &[(String, String)],
        canonical: &str,
        removed: &mut Vec<String>,
    ) -> Result<(), String> {
        let mut deleted_any = false;
        for (name, _) in existing {
            if name.eq_ignore_ascii_case(canonical) {
                let wide = to_wide(name);
                let status = unsafe { RegDeleteValueW(hkey, wide.as_ptr()) };
                if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
                    return Err(format!("删除环境变量 {name} 失败（错误码 {status}）"));
                }
                deleted_any = true;
            }
        }
        if deleted_any {
            removed.push(canonical.to_string());
        }
        Ok(())
    }

    fn write_string_value(hkey: HKEY, name: &str, value: &str) -> Result<(), String> {
        let wide_name = to_wide(name);
        let wide_val = to_wide(value);
        let bytes: Vec<u8> = wide_val.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        let value_type = if value.contains('%') {
            REG_EXPAND_SZ
        } else {
            REG_SZ
        };
        let status = unsafe {
            RegSetValueExW(
                hkey,
                wide_name.as_ptr(),
                0,
                value_type,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!("写入环境变量 {name} 失败（错误码 {status}）"));
        }
        Ok(())
    }

    pub fn broadcast_environment_change() -> bool {
        let wide = to_wide("Environment");
        let mut result: usize = 0;
        let ret = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                wide.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                3000,
                &mut result,
            )
        };
        ret != 0
    }

    pub fn write_user_proxy_env(
        http_proxy: &str,
        https_proxy: &str,
        all_proxy: &str,
        no_proxy: Option<&str>,
    ) -> Result<EnvWriteReport, String> {
        let subkey = to_wide(ENV_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let mut status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_READ | KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) };
        }
        if status != ERROR_SUCCESS {
            return Err(format!("无法打开或创建 HKCU\\Environment（错误码 {status}）"));
        }
        let guard = RegKeyGuard(hkey);
        let existing = enumerate_env_entries(guard.0)?;

        let mut report = EnvWriteReport::default();

        let mut targets: Vec<(&str, &str)> = vec![
            (ENV_HTTP_PROXY, http_proxy.trim()),
            (ENV_HTTPS_PROXY, https_proxy.trim()),
            (ENV_ALL_PROXY, all_proxy.trim()),
        ];
        if let Some(np) = no_proxy {
            targets.push((ENV_NO_PROXY, np.trim()));
        }

        for (canonical, value) in targets {
            let mut temp_removed = Vec::new();
            delete_case_insensitive_keys(guard.0, &existing, canonical, &mut temp_removed)?;
            if value.is_empty() {
                report.removed_keys.extend(temp_removed);
            } else {
                write_string_value(guard.0, canonical, value)?;
                report.updated_keys.push(canonical.to_string());
            }
        }

        drop(guard);
        report.broadcast_ok = broadcast_environment_change();
        Ok(report)
    }

    pub fn clear_user_proxy_env(clear_no_proxy: bool) -> Result<EnvWriteReport, String> {
        write_user_proxy_env("", "", "", if clear_no_proxy { Some("") } else { None })
    }

    fn query_reg_dword(hkey: HKEY, name: &str) -> Option<u32> {
        let wide = to_wide(name);
        let mut value_type: REG_VALUE_TYPE = 0;
        let mut data: u32 = 0;
        let mut data_len = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                null_mut(),
                &mut value_type,
                (&mut data as *mut u32).cast::<u8>(),
                &mut data_len,
            )
        };
        if status == ERROR_SUCCESS && value_type == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }

    fn query_reg_string(hkey: HKEY, name: &str) -> Option<String> {
        let wide = to_wide(name);
        let mut value_type: REG_VALUE_TYPE = 0;
        let mut data_len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                null_mut(),
                &mut value_type,
                null_mut(),
                &mut data_len,
            )
        };
        if status != ERROR_SUCCESS || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) {
            return None;
        }
        let mut buf = vec![0u8; data_len as usize];
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                null_mut(),
                &mut value_type,
                buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if status == ERROR_SUCCESS {
            Some(decode_wide_bytes(&buf[..data_len as usize]))
        } else {
            None
        }
    }

    pub fn read_system_proxy() -> SystemProxyInfo {
        let subkey = to_wide(WININET_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return SystemProxyInfo::default();
        }
        let guard = RegKeyGuard(hkey);
        let enabled = query_reg_dword(guard.0, "ProxyEnable").unwrap_or(0) != 0;
        let server = query_reg_string(guard.0, "ProxyServer").unwrap_or_default();
        let override_str = query_reg_string(guard.0, "ProxyOverride").unwrap_or_default();
        parse_wininet_proxy(enabled, &server, &override_str)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn read_user_proxy_env() -> Result<ProxyEnvValues, String> {
        Ok(ProxyEnvValues {
            http_proxy: std::env::var(ENV_HTTP_PROXY).unwrap_or_default(),
            https_proxy: std::env::var(ENV_HTTPS_PROXY).unwrap_or_default(),
            all_proxy: std::env::var(ENV_ALL_PROXY).unwrap_or_default(),
            no_proxy: std::env::var(ENV_NO_PROXY).unwrap_or_default(),
            present_keys: vec![],
        })
    }

    pub fn write_user_proxy_env(
        _http_proxy: &str,
        _https_proxy: &str,
        _all_proxy: &str,
        _no_proxy: Option<&str>,
    ) -> Result<EnvWriteReport, String> {
        Err("当前平台暂不支持写入 Windows 注册表环境变量".into())
    }

    pub fn clear_user_proxy_env(_clear_no_proxy: bool) -> Result<EnvWriteReport, String> {
        Err("当前平台暂不支持清除 Windows 注册表环境变量".into())
    }

    pub fn read_system_proxy() -> SystemProxyInfo {
        SystemProxyInfo::default()
    }
}

pub use platform::{
    clear_user_proxy_env, read_system_proxy, read_user_proxy_env, write_user_proxy_env,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_unified_wininet_server() {
        let info = parse_wininet_proxy(true, "127.0.0.1:7897", "localhost;127.*;10.*;<local>");
        assert!(info.enabled);
        assert_eq!(info.http_proxy, "http://127.0.0.1:7897");
        assert_eq!(info.https_proxy, "http://127.0.0.1:7897");
        assert_eq!(info.all_proxy, "http://127.0.0.1:7897");
        assert_eq!(info.no_proxy, "localhost,127.0.0.0/8,10.0.0.0/8,127.0.0.1,::1");
    }

    #[test]
    fn parse_per_protocol_wininet_server() {
        let info = parse_wininet_proxy(
            true,
            "http=127.0.0.1:10809;https=127.0.0.1:10809;socks=127.0.0.1:10808",
            "*.corp.local;192.168.*",
        );
        assert_eq!(info.http_proxy, "http://127.0.0.1:10809");
        assert_eq!(info.https_proxy, "http://127.0.0.1:10809");
        assert_eq!(info.all_proxy, "socks5://127.0.0.1:10808");
        assert_eq!(info.no_proxy, ".corp.local,192.168.0.0/16");
    }
}
