mod probe;
mod registry_env;

use probe::{
    scan_local_proxy_ports, test_proxy_endpoint, validate_no_proxy, validate_proxy_url,
    DetectedLocalProxy, ProxyEndpointTestResult,
};
use registry_env::{
    clear_user_proxy_env, read_system_proxy, read_user_proxy_env, write_user_proxy_env,
    EnvWriteReport, ProxyEnvValues, SystemProxyInfo,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sideweave_plugin_api::{
    ErrorCode, PluginError, PluginHoverPreview, PluginManifest, PluginRequest, PluginRequestKind,
    PluginResponse, PluginRuntime, PluginTrust, PluginUi, PluginUiKind, API_VERSION,
    MANIFEST_VERSION,
};
use sideweave_plugin_sdk::{success_response, Plugin, PluginContext};

const PLUGIN_ID: &str = "proxy_env";
const STATE_KEY: &str = "state";
const DEFAULT_NO_PROXY: &str = "localhost,127.0.0.1,::1";

sideweave_plugin_sdk::export_plugin_dylib!(ProxyEnvPlugin);

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ProxyConfig {
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
}

impl ProxyConfig {
    fn trimmed(&self) -> Self {
        Self {
            http_proxy: self.http_proxy.trim().to_string(),
            https_proxy: self.https_proxy.trim().to_string(),
            all_proxy: self.all_proxy.trim().to_string(),
            no_proxy: self.no_proxy.trim().to_string(),
        }
    }

    fn has_any_proxy(&self) -> bool {
        !self.http_proxy.trim().is_empty()
            || !self.https_proxy.trim().is_empty()
            || !self.all_proxy.trim().is_empty()
    }

    fn matches_env(&self, env: &ProxyEnvValues, manage_no_proxy: bool) -> bool {
        let base_match = self.http_proxy.trim() == env.http_proxy.trim()
            && self.https_proxy.trim() == env.https_proxy.trim()
            && self.all_proxy.trim() == env.all_proxy.trim();
        if !base_match {
            return false;
        }
        if manage_no_proxy {
            self.no_proxy.trim() == env.no_proxy.trim()
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProxyProfile {
    pub id: String,
    pub name: String,
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
    pub manage_no_proxy: bool,
}

impl ProxyProfile {
    fn as_config(&self) -> ProxyConfig {
        ProxyConfig {
            http_proxy: self.http_proxy.clone(),
            https_proxy: self.https_proxy.clone(),
            all_proxy: self.all_proxy.clone(),
            no_proxy: self.no_proxy.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ProxyProfileInput {
    pub id: String,
    pub name: String,
    pub http_proxy: String,
    pub https_proxy: String,
    pub all_proxy: String,
    pub no_proxy: String,
    pub manage_no_proxy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct StoredState {
    initialized: bool,
    profiles: Vec<ProxyProfile>,
    active_profile_id: Option<String>,
    draft: ProxyConfig,
    manage_no_proxy: bool,
    quick_mode: bool,
}

impl Default for StoredState {
    fn default() -> Self {
        Self {
            initialized: false,
            profiles: Vec::new(),
            active_profile_id: None,
            draft: ProxyConfig {
                http_proxy: "http://127.0.0.1:7897".into(),
                https_proxy: "http://127.0.0.1:7897".into(),
                all_proxy: "http://127.0.0.1:7897".into(),
                no_proxy: DEFAULT_NO_PROXY.into(),
            },
            manage_no_proxy: true,
            quick_mode: true,
        }
    }
}

fn default_profiles() -> Vec<ProxyProfile> {
    vec![
        ProxyProfile {
            id: "preset-clash-7897".into(),
            name: "Clash / Mihomo (7897)".into(),
            http_proxy: "http://127.0.0.1:7897".into(),
            https_proxy: "http://127.0.0.1:7897".into(),
            all_proxy: "http://127.0.0.1:7897".into(),
            no_proxy: DEFAULT_NO_PROXY.into(),
            manage_no_proxy: true,
        },
        ProxyProfile {
            id: "preset-clash-7890".into(),
            name: "Clash 经典 (7890)".into(),
            http_proxy: "http://127.0.0.1:7890".into(),
            https_proxy: "http://127.0.0.1:7890".into(),
            all_proxy: "http://127.0.0.1:7890".into(),
            no_proxy: DEFAULT_NO_PROXY.into(),
            manage_no_proxy: true,
        },
        ProxyProfile {
            id: "preset-v2rayn".into(),
            name: "v2rayN (10809 / 10808)".into(),
            http_proxy: "http://127.0.0.1:10809".into(),
            https_proxy: "http://127.0.0.1:10809".into(),
            all_proxy: "socks5://127.0.0.1:10808".into(),
            no_proxy: DEFAULT_NO_PROXY.into(),
            manage_no_proxy: true,
        },
    ]
}

fn load_state(context: &PluginContext) -> StoredState {
    let mut state: StoredState = context
        .storage()
        .get(context.plugin_id(), STATE_KEY)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str(&value).ok())
        .unwrap_or_default();

    if !state.initialized {
        state.initialized = true;
        if state.profiles.is_empty() {
            state.profiles = default_profiles();
            state.active_profile_id = Some("preset-clash-7897".into());
        }
        let _ = save_state(context, &state);
    }
    state
}

fn save_state(context: &PluginContext, state: &StoredState) -> Result<(), String> {
    let serialized = serde_json::to_string(state).map_err(|error| error.to_string())?;
    context
        .storage()
        .set(context.plugin_id(), STATE_KEY, &serialized)
        .map_err(|error| error.message)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StateSnapshot {
    status: String,
    enabled: bool,
    matched_profile_id: Option<String>,
    active_profile_id: Option<String>,
    current_env: ProxyEnvValues,
    draft: ProxyConfig,
    manage_no_proxy: bool,
    quick_mode: bool,
    profiles: Vec<ProxyProfile>,
    system_proxy: SystemProxyInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_write: Option<EnvWriteReport>,
}

fn compute_status(
    state: &StoredState,
    current_env: &ProxyEnvValues,
) -> (String, Option<String>) {
    if !current_env.has_any_proxy() {
        return ("disabled".into(), None);
    }

    if let Some(active_id) = state.active_profile_id.as_deref() {
        if let Some(profile) = state.profiles.iter().find(|p| p.id == active_id) {
            if profile
                .as_config()
                .matches_env(current_env, profile.manage_no_proxy)
            {
                return ("active".into(), Some(profile.id.clone()));
            }
        }
    }

    if let Some(matched) = state
        .profiles
        .iter()
        .find(|profile| profile.as_config().matches_env(current_env, false))
    {
        return ("active".into(), Some(matched.id.clone()));
    }

    if state.draft.matches_env(current_env, state.manage_no_proxy) {
        return ("active".into(), None);
    }

    ("external".into(), None)
}

fn build_snapshot(
    state: &StoredState,
    last_write: Option<EnvWriteReport>,
) -> Result<StateSnapshot, String> {
    let current_env = read_user_proxy_env()?;
    let system_proxy = read_system_proxy();
    let (status, matched_profile_id) = compute_status(state, &current_env);
    let enabled = current_env.has_any_proxy();

    Ok(StateSnapshot {
        status,
        enabled,
        matched_profile_id,
        active_profile_id: state.active_profile_id.clone(),
        current_env,
        draft: state.draft.clone(),
        manage_no_proxy: state.manage_no_proxy,
        quick_mode: state.quick_mode,
        profiles: state.profiles.clone(),
        system_proxy,
        last_write,
    })
}

fn validate_config(config: &ProxyConfig, manage_no_proxy: bool) -> Result<ProxyConfig, String> {
    let cleaned = config.trimmed();
    validate_proxy_url(&cleaned.http_proxy)
        .map_err(|error| format!("HTTP_PROXY 格式无效：{error}"))?;
    validate_proxy_url(&cleaned.https_proxy)
        .map_err(|error| format!("HTTPS_PROXY 格式无效：{error}"))?;
    validate_proxy_url(&cleaned.all_proxy)
        .map_err(|error| format!("ALL_PROXY 格式无效：{error}"))?;
    if manage_no_proxy {
        validate_no_proxy(&cleaned.no_proxy)?;
    }
    Ok(cleaned)
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
struct ApplyPayload {
    http_proxy: String,
    https_proxy: String,
    all_proxy: String,
    no_proxy: String,
    manage_no_proxy: Option<bool>,
    quick_mode: Option<bool>,
    active_profile_id: Option<String>,
}

fn apply_config(context: &PluginContext, payload: ApplyPayload) -> Result<StateSnapshot, String> {
    let mut state = load_state(context);
    let manage_no_proxy = payload.manage_no_proxy.unwrap_or(state.manage_no_proxy);
    let config = ProxyConfig {
        http_proxy: payload.http_proxy,
        https_proxy: payload.https_proxy,
        all_proxy: payload.all_proxy,
        no_proxy: payload.no_proxy,
    };
    let cleaned = validate_config(&config, manage_no_proxy)?;
    if !cleaned.has_any_proxy() {
        return Err("请至少填写 HTTP_PROXY、HTTPS_PROXY 或 ALL_PROXY 之一；如需关闭请点击清除".into());
    }

    let report = write_user_proxy_env(
        &cleaned.http_proxy,
        &cleaned.https_proxy,
        &cleaned.all_proxy,
        if manage_no_proxy {
            Some(&cleaned.no_proxy)
        } else {
            None
        },
    )?;

    state.draft = cleaned;
    state.manage_no_proxy = manage_no_proxy;
    if let Some(quick_mode) = payload.quick_mode {
        state.quick_mode = quick_mode;
    }
    if let Some(profile_id) = payload.active_profile_id {
        state.active_profile_id = if profile_id.trim().is_empty() {
            None
        } else {
            Some(profile_id)
        };
    }
    save_state(context, &state)?;
    build_snapshot(&state, Some(report))
}

fn clear_proxy(context: &PluginContext, clear_no_proxy: bool) -> Result<StateSnapshot, String> {
    let state = load_state(context);
    let report = clear_user_proxy_env(clear_no_proxy)?;
    build_snapshot(&state, Some(report))
}

fn toggle_proxy(context: &PluginContext) -> Result<StateSnapshot, String> {
    let mut state = load_state(context);
    let current = read_user_proxy_env()?;

    if current.has_any_proxy() {
        let report = clear_user_proxy_env(state.manage_no_proxy)?;
        return build_snapshot(&state, Some(report));
    }

    let mut target = if let Some(active_id) = state.active_profile_id.as_deref() {
        state
            .profiles
            .iter()
            .find(|p| p.id == active_id)
            .map(ProxyProfile::as_config)
            .unwrap_or_else(|| state.draft.clone())
    } else {
        state.draft.clone()
    };

    if !target.has_any_proxy() {
        let sys = read_system_proxy();
        if !sys.http_proxy.is_empty() || !sys.https_proxy.is_empty() || !sys.all_proxy.is_empty() {
            target = ProxyConfig {
                http_proxy: sys.http_proxy,
                https_proxy: sys.https_proxy,
                all_proxy: sys.all_proxy,
                no_proxy: if sys.no_proxy.is_empty() {
                    DEFAULT_NO_PROXY.into()
                } else {
                    sys.no_proxy
                },
            };
        } else if let Some(first) = state.profiles.first() {
            target = first.as_config();
            state.active_profile_id = Some(first.id.clone());
        } else {
            return Err("暂无可恢复的代理配置，请先填写或添加一个预设".into());
        }
    }

    let cleaned = validate_config(&target, state.manage_no_proxy)?;
    let report = write_user_proxy_env(
        &cleaned.http_proxy,
        &cleaned.https_proxy,
        &cleaned.all_proxy,
        if state.manage_no_proxy {
            Some(&cleaned.no_proxy)
        } else {
            None
        },
    )?;
    state.draft = cleaned;
    save_state(context, &state)?;
    build_snapshot(&state, Some(report))
}

fn save_profile(context: &PluginContext, input: ProxyProfileInput) -> Result<StateSnapshot, String> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err("预设名称不能为空".into());
    }
    let config = ProxyConfig {
        http_proxy: input.http_proxy,
        https_proxy: input.https_proxy,
        all_proxy: input.all_proxy,
        no_proxy: input.no_proxy,
    };
    let cleaned = validate_config(&config, input.manage_no_proxy)?;
    if !cleaned.has_any_proxy() {
        return Err("预设至少需要填写一个代理地址".into());
    }

    let mut state = load_state(context);
    let id = if input.id.trim().is_empty() {
        uuid::Uuid::new_v4().to_string()
    } else {
        input.id.trim().to_string()
    };

    let profile = ProxyProfile {
        id: id.clone(),
        name: name.to_string(),
        http_proxy: cleaned.http_proxy,
        https_proxy: cleaned.https_proxy,
        all_proxy: cleaned.all_proxy,
        no_proxy: cleaned.no_proxy,
        manage_no_proxy: input.manage_no_proxy,
    };

    if let Some(existing) = state.profiles.iter_mut().find(|item| item.id == id) {
        *existing = profile;
    } else {
        state.profiles.push(profile);
    }

    save_state(context, &state)?;
    build_snapshot(&state, None)
}

fn delete_profile(context: &PluginContext, id: &str) -> Result<StateSnapshot, String> {
    let mut state = load_state(context);
    let before = state.profiles.len();
    state.profiles.retain(|item| item.id != id);
    if state.profiles.len() == before {
        return Err("预设不存在".into());
    }
    if state.active_profile_id.as_deref() == Some(id) {
        state.active_profile_id = None;
    }
    save_state(context, &state)?;
    build_snapshot(&state, None)
}

fn activate_profile(context: &PluginContext, id: &str) -> Result<StateSnapshot, String> {
    let mut state = load_state(context);
    let profile = state
        .profiles
        .iter()
        .find(|item| item.id == id)
        .cloned()
        .ok_or_else(|| "预设不存在".to_string())?;

    let cleaned = validate_config(&profile.as_config(), profile.manage_no_proxy)?;
    let report = write_user_proxy_env(
        &cleaned.http_proxy,
        &cleaned.https_proxy,
        &cleaned.all_proxy,
        if profile.manage_no_proxy {
            Some(&cleaned.no_proxy)
        } else {
            None
        },
    )?;

    state.active_profile_id = Some(profile.id);
    state.draft = cleaned;
    state.manage_no_proxy = profile.manage_no_proxy;
    save_state(context, &state)?;
    build_snapshot(&state, Some(report))
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
struct TestProxyPayload {
    http_proxy: String,
    https_proxy: String,
    all_proxy: String,
}

fn run_test_proxy(payload: TestProxyPayload) -> Vec<ProxyEndpointTestResult> {
    vec![
        test_proxy_endpoint("HTTP_PROXY", &payload.http_proxy),
        test_proxy_endpoint("HTTPS_PROXY", &payload.https_proxy),
        test_proxy_endpoint("ALL_PROXY", &payload.all_proxy),
    ]
}

const ICON_POWER_ON: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 24 24' fill='none' stroke='%234ade80' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M12 2v10'/%3E%3Cpath d='M18.4 6.6a9 9 0 1 1-12.77.04'/%3E%3C/svg%3E";
const ICON_POWER_OFF: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 24 24' fill='none' stroke='%23f87171' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='M12 2v10'/%3E%3Cpath d='M18.4 6.6a9 9 0 1 1-12.77.04'/%3E%3C/svg%3E";
const ICON_PRESET: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 24 24' fill='none' stroke='%2338bdf8' stroke-width='2' stroke-linecap='round' stroke-linejoin='round'%3E%3Ccircle cx='12' cy='12' r='9'/%3E%3Cpath d='M2 12h20'/%3E%3Cpath d='M12 3a14 14 0 0 1 0 18'/%3E%3C/svg%3E";

pub struct ProxyEnvPlugin {
    manifest: PluginManifest,
}

impl Default for ProxyEnvPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyEnvPlugin {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                manifest_version: MANIFEST_VERSION,
                api_version: API_VERSION,
                id: sideweave_plugin_api::PluginId::new(PLUGIN_ID).expect("static plugin id"),
                name: "全局代理环境".into(),
                icon: "ui/icon.svg".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "一键管理 Windows 全局 HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / NO_PROXY 环境变量，支持预设切换、系统代理导入与连通性测试".into(),
                author: "SideWeave".into(),
                runtime: PluginRuntime::DynamicLibrary,
                backend: Some("plugin.dll".into()),
                trust: PluginTrust::TrustedLocal,
                auto_start: false,
                permissions: vec![
                    "storage".into(),
                    "clipboard".into(),
                    "network.connect".into(),
                ],
                ui: Some(PluginUi {
                    entry: "ui/index.html".into(),
                    kind: Some(PluginUiKind::Vue),
                    asset_root: "ui".into(),
                    initial_width: Some(760),
                    initial_height: Some(740),
                    ..Default::default()
                }),
                hover_preview: Some(PluginHoverPreview {
                    width: Some(312),
                    height: Some(260),
                    data_method: Some("get_preview".into()),
                    entry: None,
                }),
                minimum_host_version: None,
            },
        }
    }

    fn get_preview(&self, context: &PluginContext) -> Result<Value, String> {
        let state = load_state(context);
        let env = read_user_proxy_env()?;
        let (status, matched_id) = compute_status(&state, &env);
        let enabled = env.has_any_proxy();

        let (preview_status, status_text, subtitle) = if enabled {
            let endpoint = env.primary_endpoint().unwrap_or("已配置");
            let label = if status == "external" {
                "外部修改"
            } else {
                "代理已开启"
            };
            (
                if status == "external" {
                    "warning"
                } else {
                    "online"
                },
                label,
                format!("当前生效：{endpoint}"),
            )
        } else {
            (
                "info",
                "已关闭",
                "未设置全局代理环境变量（直连）".to_string(),
            )
        };

        let mut items: Vec<Value> = Vec::new();
        items.push(if enabled {
            json!({
                "id": "toggle-off",
                "title": "一键清除全局代理",
                "tooltip": "删除 HKCU\\Environment 中的代理环境变量并广播刷新",
                "icon": ICON_POWER_OFF,
                "method": "toggle_proxy",
                "payload": {}
            })
        } else {
            let target_name = state
                .active_profile_id
                .as_deref()
                .and_then(|id| state.profiles.iter().find(|p| p.id == id))
                .map(|p| p.name.as_str())
                .unwrap_or("上次配置");
            json!({
                "id": "toggle-on",
                "title": format!("一键开启（{target_name}）"),
                "tooltip": "写入全局代理环境变量并广播刷新",
                "icon": ICON_POWER_ON,
                "method": "toggle_proxy",
                "payload": {}
            })
        });

        for profile in state.profiles.iter().take(5) {
            let is_current = matched_id.as_deref() == Some(profile.id.as_str());
            let endpoint = [
                profile.http_proxy.as_str(),
                profile.https_proxy.as_str(),
                profile.all_proxy.as_str(),
            ]
            .into_iter()
            .find(|v| !v.trim().is_empty())
            .unwrap_or("");
            items.push(json!({
                "id": profile.id,
                "title": if is_current { format!("✓ {}", profile.name) } else { profile.name.clone() },
                "tooltip": format!("切换到 {}（{}）", profile.name, endpoint),
                "icon": ICON_PRESET,
                "method": "activate_profile",
                "payload": { "id": profile.id }
            }));
        }

        Ok(json!({
            "title": "全局代理环境",
            "subtitle": subtitle,
            "status": preview_status,
            "stateText": status_text,
            "statusText": status_text,
            "items": items,
            "actions": [
                { "id": "open", "label": "配置代理", "primary": true }
            ]
        }))
    }

    fn call(&self, request: &PluginRequest, context: &PluginContext) -> Result<Value, String> {
        match request.method.as_deref() {
            Some("get_state") => {
                let state = load_state(context);
                to_json(build_snapshot(&state, None)?)
            }
            Some("apply_config") => {
                let payload: ApplyPayload = serde_json::from_value(request.payload.clone())
                    .map_err(|error| format!("请求参数格式无效：{error}"))?;
                to_json(apply_config(context, payload)?)
            }
            Some("clear_proxy") => {
                let clear_no_proxy = request
                    .payload
                    .get("clear_no_proxy")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                to_json(clear_proxy(context, clear_no_proxy)?)
            }
            Some("toggle_proxy") => to_json(toggle_proxy(context)?),
            Some("save_profile") => {
                let input: ProxyProfileInput = parse_field(&request.payload, "profile")?;
                to_json(save_profile(context, input)?)
            }
            Some("delete_profile") => {
                let id = string_field(&request.payload, "id")?;
                to_json(delete_profile(context, &id)?)
            }
            Some("activate_profile") => {
                let id = string_field(&request.payload, "id")?;
                to_json(activate_profile(context, &id)?)
            }
            Some("detect_system_proxy") => to_json(read_system_proxy()),
            Some("scan_local_ports") => {
                let detected: Vec<DetectedLocalProxy> = scan_local_proxy_ports();
                to_json(detected)
            }
            Some("test_proxy") => {
                let payload: TestProxyPayload = serde_json::from_value(request.payload.clone())
                    .map_err(|error| format!("测试参数格式无效：{error}"))?;
                to_json(run_test_proxy(payload))
            }
            Some("get_preview") => self.get_preview(context),
            Some(method) => Err(format!("不支持的方法：{method}")),
            None => Err("缺少插件方法".into()),
        }
    }
}

impl Plugin for ProxyEnvPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn handle(&mut self, request: PluginRequest, context: &PluginContext) -> PluginResponse {
        if !matches!(request.kind, PluginRequestKind::Call) {
            return success_response(&request, Value::Null);
        }
        match self.call(&request, context) {
            Ok(result) => success_response(&request, result),
            Err(message) => PluginResponse {
                request_id: request.request_id,
                plugin_id: request.plugin_id,
                ok: false,
                result: Value::Null,
                error: Some(PluginError {
                    code: ErrorCode::Internal,
                    message,
                }),
            },
        }
    }
}

fn to_json<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn parse_field<T: for<'de> Deserialize<'de>>(payload: &Value, key: &str) -> Result<T, String> {
    payload
        .get(key)
        .cloned()
        .ok_or_else(|| format!("缺少字段：{key}"))
        .and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string()))
}

fn string_field(payload: &Value, key: &str) -> Result<String, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("缺少字段：{key}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_has_hover_preview_and_expected_id() {
        let plugin = ProxyEnvPlugin::new();
        assert_eq!(plugin.manifest().id.as_str(), "proxy_env");
        let hover = plugin
            .manifest()
            .hover_preview
            .as_ref()
            .expect("hover preview should be configured");
        assert_eq!(hover.data_method.as_deref(), Some("get_preview"));
    }

    #[test]
    fn compute_status_detects_disabled_active_and_external() {
        let mut state = StoredState::default();
        state.profiles = default_profiles();
        state.active_profile_id = Some("preset-clash-7897".into());

        let empty_env = ProxyEnvValues::default();
        assert_eq!(compute_status(&state, &empty_env), ("disabled".into(), None));

        let active_env = ProxyEnvValues {
            http_proxy: "http://127.0.0.1:7897".into(),
            https_proxy: "http://127.0.0.1:7897".into(),
            all_proxy: "http://127.0.0.1:7897".into(),
            no_proxy: DEFAULT_NO_PROXY.into(),
            present_keys: vec![],
        };
        assert_eq!(
            compute_status(&state, &active_env),
            ("active".into(), Some("preset-clash-7897".into()))
        );

        let external_env = ProxyEnvValues {
            http_proxy: "http://10.0.0.2:3128".into(),
            https_proxy: String::new(),
            all_proxy: String::new(),
            no_proxy: String::new(),
            present_keys: vec!["HTTP_PROXY".into()],
        };
        assert_eq!(
            compute_status(&state, &external_env),
            ("external".into(), None)
        );
    }

    #[test]
    fn validate_config_rejects_bad_url() {
        let bad = ProxyConfig {
            http_proxy: "not-a-url".into(),
            ..Default::default()
        };
        assert!(validate_config(&bad, true).is_err());
    }
}
