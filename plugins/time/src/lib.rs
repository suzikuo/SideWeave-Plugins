use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use chrono::{Datelike, Local};
use serde::Deserialize;
use serde_json::{json, Value};
use sideweave_plugin_api::{
    ErrorCode, PluginError, PluginEvent, PluginManifest, PluginRequest, PluginRequestKind,
    PluginResponse, PluginRuntime, PluginTrust, PluginUi, PluginUiKind, API_VERSION,
    MANIFEST_VERSION,
};
use sideweave_plugin_sdk::{
    success_response, DesktopNotificationKind, DesktopNotificationOptions, HostServices, Plugin,
    PluginContext, WindowEvent, WindowEventHandler, WindowSpec,
};

mod model;
mod scheduler;

#[cfg(windows)]
mod clock_menu;
#[cfg(windows)]
mod native_clock;

use model::{
    alarm_from_input, chinese_weekday, clock_size, format_remaining_cn, validate_alarm, AlarmInput,
    ClockStyle, NotificationMethod, TimeSnapshot, CLOCK_WINDOW, MAX_NOTIFICATION_DURATION_SECS,
    MIN_NOTIFICATION_DURATION_SECS, PLUGIN_ID,
};
use scheduler::{notify_with_settings, TimeEngine};

sideweave_plugin_sdk::export_plugin_dylib!(TimePlugin);

pub struct TimePlugin {
    manifest: PluginManifest,
    engine: Arc<TimeEngine>,
    dispatcher: Arc<WindowDispatcher>,
}

impl Default for TimePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl TimePlugin {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                manifest_version: MANIFEST_VERSION,
                api_version: API_VERSION,
                id: sideweave_plugin_api::PluginId::new(PLUGIN_ID).expect("static plugin id"),
                name: "时钟".into(),
                icon: "ui/icon.svg".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "时钟、闹钟、抗锯齿悬浮钟、番茄钟与快捷倒计时".into(),
                author: "SideWeave".into(),
                runtime: PluginRuntime::DynamicLibrary,
                backend: Some("plugin.dll".into()),
                trust: PluginTrust::TrustedLocal,
                permissions: vec![
                    "storage".into(),
                    "window.create".into(),
                    "window.manage".into(),
                    "event.publish".into(),
                    "notification.desktop".into(),
                    "notification.sidebar".into(),
                    "notification.system".into(),
                ],
                ui: Some(PluginUi {
                    entry: "ui/index.html".into(),
                    kind: Some(PluginUiKind::Html),
                    asset_root: "ui".into(),
                    initial_width: Some(820),
                    initial_height: Some(760),
                    ..Default::default()
                }),
                hover_preview: Some(sideweave_plugin_api::PluginHoverPreview {
                    width: Some(292),
                    height: Some(200),
                    data_method: Some("get_preview".into()),
                    entry: None,
                }),
                auto_start: true,
                minimum_host_version: None,
            },
            engine: Arc::new(TimeEngine::new()),
            dispatcher: Arc::new(WindowDispatcher::new()),
        }
    }

    fn activate(&mut self, context: &PluginContext) -> Result<(), String> {
        self.dispatcher.stop();
        self.engine.stop();
        let state = self
            .engine
            .load_from_storage(context.services(), context.plugin_id());
        self.dispatcher.start(
            context.services_arc(),
            context.plugin_id().clone(),
            Arc::clone(&self.engine),
        );
        if state.clock_style.clock_visible {
            // Dispatch window creation asynchronously OFF the dylib `Invocation::lock`
            // so `WindowEvent::NativeHandleAvailable` / `Resized` can never deadlock!
            self.dispatcher.send(WindowCmd::Create {
                style: state.clock_style.clone(),
            });
        }
        self.engine
            .start(context.services_arc(), context.plugin_id().clone());
        Ok(())
    }

    fn call(&self, request: &PluginRequest, context: &PluginContext) -> Result<Value, String> {
        match request.method.as_deref() {
            Some("get_preview") => Ok(build_hover_preview(&self.engine.snapshot())),
            Some("list_alarms") => Ok(json!(self.engine.snapshot().alarms)),
            Some("snapshot") => Ok(json!(self.engine.snapshot())),
            Some("add_alarm") => {
                let input: AlarmInput = parse(&request.payload, "alarm")?;
                validate_alarm(&input)?;
                let alarm = alarm_from_input(uuid::Uuid::new_v4().to_string(), input);
                let (persisted, snap) = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    guard.persisted.alarms.push(alarm.clone());
                    (
                        guard.persisted.clone(),
                        guard.build_snapshot(Local::now()),
                    )
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                self.engine.notify_wake();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(alarm))
            }
            Some("update_alarm") => {
                let id = string_field(&request.payload, "id")?;
                let input: AlarmInput = parse(&request.payload, "alarm")?;
                validate_alarm(&input)?;
                let (result, persisted, snap) = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    let alarm = guard
                        .persisted
                        .alarms
                        .iter_mut()
                        .find(|a| a.id == id)
                        .ok_or_else(|| "闹钟不存在".to_string())?;
                    *alarm = alarm_from_input(id, input);
                    let res = alarm.clone();
                    (
                        res,
                        guard.persisted.clone(),
                        guard.build_snapshot(Local::now()),
                    )
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                self.engine.notify_wake();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(result))
            }
            Some("remove_alarm") => {
                let id = string_field(&request.payload, "id")?;
                let (persisted, snap) = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    let before = guard.persisted.alarms.len();
                    guard.persisted.alarms.retain(|a| a.id != id);
                    if guard.persisted.alarms.len() == before {
                        return Err("闹钟不存在".into());
                    }
                    (
                        guard.persisted.clone(),
                        guard.build_snapshot(Local::now()),
                    )
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                self.engine.notify_wake();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(Value::Null)
            }
            Some("save_notification_method") => {
                let method: NotificationMethod = parse(&request.payload, "method")?;
                let persisted = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    guard.persisted.notification_method = method;
                    guard.persisted.clone()
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                Ok(json!(method))
            }
            Some("save_notification_duration") => {
                let duration_secs = request
                    .payload
                    .get("duration_secs")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| "缺少有效的 duration_secs 字段".to_string())?;
                if !(MIN_NOTIFICATION_DURATION_SECS..=MAX_NOTIFICATION_DURATION_SECS)
                    .contains(&duration_secs)
                {
                    return Err(format!(
                        "通知时长需在 {MIN_NOTIFICATION_DURATION_SECS} 到 {MAX_NOTIFICATION_DURATION_SECS} 秒之间"
                    ));
                }
                let persisted = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    guard.persisted.notification_duration_secs = duration_secs;
                    guard.persisted.clone()
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                Ok(json!(duration_secs))
            }
            Some("set_alarm_clock_flash") => {
                let enabled = request
                    .payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| "缺少有效的 enabled 字段".to_string())?;
                let (persisted, snap) = {
                    let mut guard = self.engine.inner.lock().unwrap();
                    guard.persisted.alarm_clock_flash_enabled = enabled;
                    (
                        guard.persisted.clone(),
                        guard.build_snapshot(Local::now()),
                    )
                };
                TimeEngine::persist_state(context.services(), context.plugin_id(), &persisted)?;
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(enabled))
            }
            Some("toggle_clock") => {
                toggle_clock(
                    context.services(),
                    context.plugin_id(),
                    &self.engine,
                    &self.dispatcher,
                )?;
                Ok(json!(self.engine.snapshot()))
            }
            Some("set_pinned") => {
                let enabled = request
                    .payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                apply_pinned(
                    context.services(),
                    context.plugin_id(),
                    &self.engine,
                    &self.dispatcher,
                    enabled,
                )?;
                Ok(json!(self.engine.snapshot()))
            }
            Some("toggle_pinned") => {
                let next = !self.engine.clock_style().pinned;
                apply_pinned(
                    context.services(),
                    context.plugin_id(),
                    &self.engine,
                    &self.dispatcher,
                    next,
                )?;
                Ok(json!(self.engine.snapshot()))
            }
            Some("reset_clock_position") => {
                reset_clock_position(
                    context.services(),
                    context.plugin_id(),
                    &self.engine,
                    &self.dispatcher,
                )?;
                Ok(json!(self.engine.snapshot()))
            }
            Some("get_clock_style") => Ok(json!(self.engine.clock_style())),
            Some("save_clock_style") => {
                let style: ClockStyle = parse(&request.payload, "style")?;
                apply_clock_style(
                    context.services(),
                    context.plugin_id(),
                    &self.engine,
                    &self.dispatcher,
                    style,
                )?;
                Ok(json!(self.engine.snapshot()))
            }
            Some("pomo_toggle") => {
                let snap = self.engine.pomo_toggle();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("pomo_reset") => {
                let snap = self.engine.pomo_reset();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("pomo_skip") => {
                let snap = self.engine.pomo_skip();
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("timer_start") => {
                let id = request
                    .payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let label = request
                    .payload
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let total_secs = request
                    .payload
                    .get("total_secs")
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(300);
                let snap = self.engine.timer_start(
                    context.services(),
                    context.plugin_id(),
                    id,
                    label,
                    total_secs,
                )?;
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("timer_reset") => {
                let id = string_field(&request.payload, "id")?;
                let snap = self
                    .engine
                    .timer_reset(context.services(), context.plugin_id(), &id)?;
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("timer_remove") => {
                let id = string_field(&request.payload, "id")?;
                let snap = self
                    .engine
                    .timer_remove(context.services(), context.plugin_id(), &id)?;
                broadcast_snapshot(context.services(), context.plugin_id(), &snap);
                Ok(json!(snap))
            }
            Some("test_notify") => {
                let (method, duration_secs) = {
                    let g = self.engine.inner.lock().unwrap();
                    (
                        g.persisted.notification_method,
                        g.persisted.notification_duration_secs,
                    )
                };
                notify_with_settings(
                    context.services(),
                    context.plugin_id(),
                    method,
                    duration_secs,
                    &DesktopNotificationOptions::new(
                        "SideWeave 时钟测试提醒",
                        "当前通知通道工作正常，闹钟与番茄钟将按此方式提醒。",
                    )
                    .with_kind(DesktopNotificationKind::Info),
                )
                .map_err(|e| e.message)?;
                Ok(Value::Null)
            }
            Some("notify") => {
                let title = string_field(&request.payload, "title")?;
                let body = string_field(&request.payload, "body")?;
                let (method, duration_secs) = {
                    let g = self.engine.inner.lock().unwrap();
                    (
                        g.persisted.notification_method,
                        g.persisted.notification_duration_secs,
                    )
                };
                notify_with_settings(
                    context.services(),
                    context.plugin_id(),
                    method,
                    duration_secs,
                    &DesktopNotificationOptions::new(title, body)
                        .with_kind(DesktopNotificationKind::Alarm),
                )
                .map_err(|e| e.message)?;
                Ok(Value::Null)
            }
            Some("raise_clock") => {
                self.dispatcher.send(WindowCmd::Focus);
                Ok(Value::Null)
            }
            Some("window_position") => {
                let style = self.engine.clock_style();
                Ok(json!(style.pos_x.zip(style.pos_y)))
            }
            Some(method) => Err(format!("不支持的时钟方法: {method}")),
            None => Err("缺少插件方法".into()),
        }
    }
}

impl Plugin for TimePlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn handle(&mut self, request: PluginRequest, context: &PluginContext) -> PluginResponse {
        match &request.kind {
            PluginRequestKind::Activate => match self.activate(context) {
                Ok(()) => success_response(&request, Value::Null),
                Err(message) => error_response(request, message),
            },
            PluginRequestKind::Deactivate | PluginRequestKind::Shutdown => {
                self.dispatcher.stop();
                self.engine.stop();
                #[cfg(windows)]
                native_clock::detach(CLOCK_WINDOW);
                success_response(&request, Value::Null)
            }
            PluginRequestKind::Call => match self.call(&request, context) {
                Ok(result) => success_response(&request, result),
                Err(message) => error_response(request, message),
            },
            PluginRequestKind::GetInfo => success_response(&request, json!(self.manifest())),
        }
    }
}

fn error_response(request: PluginRequest, message: String) -> PluginResponse {
    PluginResponse {
        request_id: request.request_id,
        plugin_id: request.plugin_id,
        ok: false,
        result: Value::Null,
        error: Some(PluginError {
            code: ErrorCode::Internal,
            message,
        }),
    }
}

fn parse<T: for<'de> Deserialize<'de>>(payload: &Value, key: &str) -> Result<T, String> {
    payload
        .get(key)
        .cloned()
        .ok_or_else(|| format!("缺少字段: {key}"))
        .and_then(|v| serde_json::from_value(v).map_err(|e| format!("字段 {key} 无效: {e}")))
}

fn string_field(payload: &Value, name: &str) -> Result<String, String> {
    payload
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("缺少字段: {name}"))
}

fn build_hover_preview(snap: &TimeSnapshot) -> Value {
    let now = Local::now();
    let now_ts = now.timestamp();
    let weekday = chinese_weekday(now.weekday().num_days_from_sunday() as u8);
    let enabled_alarms = snap.alarms.iter().filter(|a| a.enabled).count();

    let (status, status_text, state_text, progress) = if snap.pomodoro.running {
        let rem = snap.pomodoro.remaining_secs;
        let phase_lbl = if snap.pomodoro.phase == "work" {
            "专注"
        } else {
            "休息"
        };
        let txt = format!("{phase_lbl} {:02}:{:02}", rem / 60, rem % 60);
        let total = snap.pomodoro.total_secs.max(1);
        (
            "busy",
            txt.clone(),
            txt,
            Some(json!({
                "value": total.saturating_sub(rem),
                "max": total,
                "label": format!("番茄钟 · 今日已完成 {} 轮", snap.pomodoro.rounds_today)
            })),
        )
    } else if let Some(timer) = snap.timers.iter().find(|t| t.running) {
        let rem = timer.remaining_secs;
        let txt = format!("倒计时 {:02}:{:02}", rem / 60, rem % 60);
        let total = timer.total_secs.max(1);
        (
            "busy",
            txt.clone(),
            txt,
            Some(json!({
                "value": total.saturating_sub(rem),
                "max": total,
                "label": timer.label
            })),
        )
    } else {
        let clock_str = now.format("%H:%M:%S").to_string();
        ("online", clock_str.clone(), clock_str, None)
    };

    let next_metric_value = if let Some(next) = &snap.next {
        let rem = (next.at_secs - now_ts).max(0);
        format_remaining_cn(rem)
    } else {
        format!("{enabled_alarms} 个启用")
    };
    let next_metric_label = if snap.next.is_some() {
        "下个闹钟"
    } else {
        "闹钟状态"
    };

    let mut actions = vec![json!({
        "id": "toggle_clock",
        "label": if snap.clock_style.clock_visible { "隐藏悬浮钟" } else { "显示悬浮钟" },
        "method": "toggle_clock",
        "primary": !snap.clock_style.clock_visible && !snap.clock_style.pinned
    })];

    if snap.clock_style.clock_visible {
        actions.push(json!({
            "id": "toggle_pinned",
            "label": if snap.clock_style.pinned { "取消固定穿透" } else { "固定穿透" },
            "method": "toggle_pinned",
            "primary": snap.clock_style.pinned
        }));
    }
    if snap.clock_style.skin == "pomodoro" || snap.pomodoro.running {
        actions.push(json!({
            "id": "pomo_toggle",
            "label": if snap.pomodoro.running { "暂停番茄" } else { "开始番茄" },
            "method": "pomo_toggle"
        }));
    }

    let mut payload = json!({
        "title": "时钟与专注",
        "status": status,
        "statusText": status_text,
        "stateText": state_text,
        "subtitle": format!("{} · {}", now.format("%Y年%m月%d日"), weekday),
        "metrics": [
            { "label": next_metric_label, "value": next_metric_value },
            { "label": "今日番茄", "value": format!("{} 轮", snap.pomodoro.rounds_today) }
        ],
        "actions": actions
    });
    if let Some(p) = progress {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("progress".into(), p);
        }
    }
    payload
}

pub(crate) fn sync_clock_snapshot(services: &dyn HostServices, snap: &TimeSnapshot) {
    #[cfg(windows)]
    {
        let _ = services;
        native_clock::update_snapshot(CLOCK_WINDOW, snap);
    }
    #[cfg(not(windows))]
    {
        let _ = services
            .windows()
            .emit(CLOCK_WINDOW, "time://clock-snapshot", json!(snap));
    }
}

fn sync_clock_style(services: &dyn HostServices, style: &ClockStyle) {
    #[cfg(windows)]
    {
        let _ = services;
        native_clock::update_style(CLOCK_WINDOW, style);
    }
    #[cfg(not(windows))]
    {
        let _ = services
            .windows()
            .emit(CLOCK_WINDOW, "time://clock-style", json!(style));
    }
}

fn sync_clock_visibility(services: &dyn HostServices, visible: bool) {
    #[cfg(not(windows))]
    let _ = services
        .windows()
        .emit(CLOCK_WINDOW, "time://clock-visibility", json!(visible));
    #[cfg(windows)]
    let _ = (services, visible);
}

fn sync_clickthrough(services: &dyn HostServices, enabled: bool) {
    #[cfg(windows)]
    {
        let _ = services;
        native_clock::set_pinned(CLOCK_WINDOW, enabled);
    }
    #[cfg(not(windows))]
    {
        let _ = services
            .windows()
            .emit(CLOCK_WINDOW, "time://clickthrough", json!(enabled));
    }
}

pub(crate) fn sync_clock_alarm(services: &dyn HostServices, payload: Value, flash_enabled: bool) {
    #[cfg(windows)]
    {
        if flash_enabled {
            native_clock::alarm(CLOCK_WINDOW);
        }
        let _ = (services, payload);
    }
    #[cfg(not(windows))]
    {
        let mut payload = payload;
        if let Value::Object(fields) = &mut payload {
            fields.insert("flash".into(), json!(flash_enabled));
        }
        let _ = services
            .windows()
            .emit(CLOCK_WINDOW, "time://alarm", payload);
    }
}

fn broadcast_snapshot(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    snap: &TimeSnapshot,
) {
    sync_clock_snapshot(services, snap);
    let _ = services.events().publish(PluginEvent {
        plugin_id: plugin_id.clone(),
        topic: "time.state".into(),
        payload: json!(snap),
    });
}

enum WindowCmd {
    Create {
        style: ClockStyle,
    },
    ResizeAndClickthrough {
        width: f64,
        height: f64,
        pinned: bool,
    },
    SetClickthrough {
        pinned: bool,
    },
    Close,
    Recreate {
        style: ClockStyle,
    },
    Focus,
    #[cfg(windows)]
    MenuAction(clock_menu::ClockMenuAction),
    PomoToggle,
    PomoReset,
    PomoSkip,
    Shutdown,
}

/// Serializes all host `services.windows()` mutations and Win32 menu/button callbacks onto a
/// dedicated worker thread that NEVER holds the host dylib `Invocation::lock`.
/// This guarantees zero AB-BA or self-deadlocks with Tauri's main UI thread `WindowEvent` callbacks.
struct WindowDispatcher {
    tx: Mutex<Option<mpsc::Sender<WindowCmd>>>,
}

impl WindowDispatcher {
    fn new() -> Self {
        Self {
            tx: Mutex::new(None),
        }
    }

    fn start(
        self: &Arc<Self>,
        services: Arc<dyn HostServices>,
        plugin_id: sideweave_plugin_api::PluginId,
        engine: Arc<TimeEngine>,
    ) {
        self.stop();
        let (tx, rx) = mpsc::channel::<WindowCmd>();
        if let Ok(mut slot) = self.tx.lock() {
            *slot = Some(tx);
        }
        let dispatcher = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("time-window-worker".into())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        WindowCmd::Create { style } => {
                            if create_clock_now(
                                Arc::clone(&services),
                                plugin_id.clone(),
                                Arc::clone(&engine),
                                Arc::clone(&dispatcher),
                                &style,
                            )
                            .is_ok()
                            {
                                let latest_style = engine.clock_style();
                                let _ = services
                                    .windows()
                                    .set_clickthrough(CLOCK_WINDOW, latest_style.pinned);
                                sync_clock_visibility(services.as_ref(), true);
                                sync_clock_style(services.as_ref(), &latest_style);
                                sync_clock_snapshot(services.as_ref(), &engine.snapshot());
                                sync_clickthrough(services.as_ref(), latest_style.pinned);
                            }
                        }
                        WindowCmd::ResizeAndClickthrough {
                            width,
                            height,
                            pinned,
                        } => {
                            let _ = services.windows().set_size(CLOCK_WINDOW, width, height);
                            // Re-assert click-through after resize so Tauri/Windows never strips WS_EX_TRANSPARENT.
                            let _ = services.windows().set_clickthrough(CLOCK_WINDOW, pinned);
                            sync_clickthrough(services.as_ref(), pinned);
                        }
                        WindowCmd::SetClickthrough { pinned } => {
                            let _ = services.windows().set_clickthrough(CLOCK_WINDOW, pinned);
                            sync_clickthrough(services.as_ref(), pinned);
                        }
                        WindowCmd::Close => {
                            let _ = services.windows().set_clickthrough(CLOCK_WINDOW, false);
                            sync_clickthrough(services.as_ref(), false);
                            sync_clock_visibility(services.as_ref(), false);
                            let _ = services.windows().close(CLOCK_WINDOW);
                        }
                        WindowCmd::Recreate { style } => {
                            let _ = services.windows().close(CLOCK_WINDOW);
                            if create_clock_now(
                                Arc::clone(&services),
                                plugin_id.clone(),
                                Arc::clone(&engine),
                                Arc::clone(&dispatcher),
                                &style,
                            )
                            .is_ok()
                            {
                                let latest_style = engine.clock_style();
                                let _ = services
                                    .windows()
                                    .set_clickthrough(CLOCK_WINDOW, latest_style.pinned);
                                sync_clock_visibility(services.as_ref(), true);
                                sync_clock_style(services.as_ref(), &latest_style);
                                sync_clock_snapshot(services.as_ref(), &engine.snapshot());
                                sync_clickthrough(services.as_ref(), latest_style.pinned);
                            }
                        }
                        WindowCmd::Focus => {
                            let _ = services.windows().focus(CLOCK_WINDOW);
                        }
                        #[cfg(windows)]
                        WindowCmd::MenuAction(action) => {
                            handle_clock_menu_action(
                                services.as_ref(),
                                &plugin_id,
                                &engine,
                                &dispatcher,
                                action,
                            );
                        }
                        WindowCmd::PomoToggle => {
                            let snap = engine.pomo_toggle();
                            broadcast_snapshot(services.as_ref(), &plugin_id, &snap);
                        }
                        WindowCmd::PomoReset => {
                            let snap = engine.pomo_reset();
                            broadcast_snapshot(services.as_ref(), &plugin_id, &snap);
                        }
                        WindowCmd::PomoSkip => {
                            let snap = engine.pomo_skip();
                            broadcast_snapshot(services.as_ref(), &plugin_id, &snap);
                        }
                        WindowCmd::Shutdown => break,
                    }
                }
            });
    }

    fn send(&self, cmd: WindowCmd) {
        if let Ok(guard) = self.tx.lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(cmd);
            }
        }
    }

    fn stop(&self) {
        if let Ok(mut slot) = self.tx.lock() {
            if let Some(tx) = slot.take() {
                let _ = tx.send(WindowCmd::Shutdown);
            }
        }
    }
}

fn apply_clock_style(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    engine: &TimeEngine,
    dispatcher: &WindowDispatcher,
    style: ClockStyle,
) -> Result<(), String> {
    let (final_style, snap) = engine.update_clock_style(services, plugin_id, style)?;
    let (width, height) = clock_size(&final_style);
    sync_clock_style(services, &final_style);
    if final_style.clock_visible {
        dispatcher.send(WindowCmd::ResizeAndClickthrough {
            width,
            height,
            pinned: final_style.pinned,
        });
    }
    broadcast_snapshot(services, plugin_id, &snap);
    let _ = services.events().publish(PluginEvent {
        plugin_id: plugin_id.clone(),
        topic: "time.clock_style".into(),
        payload: json!(final_style),
    });
    Ok(())
}

fn apply_pinned(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    engine: &TimeEngine,
    dispatcher: &WindowDispatcher,
    enabled: bool,
) -> Result<(), String> {
    let (style, persisted, snap) = {
        let mut guard = engine.inner.lock().unwrap();
        guard.persisted.clock_style.pinned = enabled;
        (
            guard.persisted.clock_style.clone(),
            guard.persisted.clone(),
            guard.build_snapshot(Local::now()),
        )
    };
    TimeEngine::persist_state(services, plugin_id, &persisted)?;
    if style.clock_visible {
        sync_clickthrough(services, enabled);
        sync_clock_style(services, &style);
        dispatcher.send(WindowCmd::SetClickthrough { pinned: enabled });
    }
    broadcast_snapshot(services, plugin_id, &snap);
    let _ = services.events().publish(PluginEvent {
        plugin_id: plugin_id.clone(),
        topic: "time.clock_style".into(),
        payload: json!(style),
    });
    Ok(())
}

fn toggle_clock(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    engine: &TimeEngine,
    dispatcher: &WindowDispatcher,
) -> Result<(), String> {
    let (visible, style, persisted, snap) = {
        let mut guard = engine.inner.lock().unwrap();
        guard.persisted.clock_style.clock_visible = !guard.persisted.clock_style.clock_visible;
        let vis = guard.persisted.clock_style.clock_visible;
        if !vis {
            guard.persisted.clock_style.pinned = false;
        }
        (
            vis,
            guard.persisted.clock_style.clone(),
            guard.persisted.clone(),
            guard.build_snapshot(Local::now()),
        )
    };
    TimeEngine::persist_state(services, plugin_id, &persisted)?;
    if visible {
        dispatcher.send(WindowCmd::Create {
            style: style.clone(),
        });
    } else {
        sync_clickthrough(services, false);
        sync_clock_visibility(services, false);
        dispatcher.send(WindowCmd::Close);
    }
    broadcast_snapshot(services, plugin_id, &snap);
    let _ = services.events().publish(PluginEvent {
        plugin_id: plugin_id.clone(),
        topic: "time.clock_style".into(),
        payload: json!(style),
    });
    Ok(())
}

fn reset_clock_position(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    engine: &TimeEngine,
    dispatcher: &WindowDispatcher,
) -> Result<(), String> {
    let (style, persisted, snap) = {
        let mut guard = engine.inner.lock().unwrap();
        guard.persisted.clock_style.pos_x = None;
        guard.persisted.clock_style.pos_y = None;
        guard.dirty_pos_deadline = None;
        (
            guard.persisted.clock_style.clone(),
            guard.persisted.clone(),
            guard.build_snapshot(Local::now()),
        )
    };
    TimeEngine::persist_state(services, plugin_id, &persisted)?;
    if style.clock_visible {
        dispatcher.send(WindowCmd::Recreate { style });
    }
    broadcast_snapshot(services, plugin_id, &snap);
    Ok(())
}

fn create_clock_now(
    services: Arc<dyn HostServices>,
    plugin_id: sideweave_plugin_api::PluginId,
    engine: Arc<TimeEngine>,
    dispatcher: Arc<WindowDispatcher>,
    style: &ClockStyle,
) -> Result<(), String> {
    let (width, height) = clock_size(style);
    let initial_snapshot = engine.snapshot();
    let handler = ClockWindowHandler {
        services: Arc::clone(&services),
        plugin_id,
        engine,
        dispatcher,
    };
    services
        .windows()
        .create(
            WindowSpec {
                id: CLOCK_WINDOW.into(),
                title: "SideWeave 时钟".into(),
                url: clock_window_url_with_snapshot(style, Some(&initial_snapshot)),
                width,
                height,
                position_px: style.pos_x.zip(style.pos_y),
                always_on_top: true,
                skip_taskbar: true,
                resizable: false,
                transparent: !cfg!(windows),
                decorations: false,
                maximizable: false,
            },
            Some(Arc::new(handler)),
        )
        .map_err(|e| e.message)
}

#[cfg(test)]
fn clock_window_url(style: &ClockStyle) -> String {
    clock_window_url_with_snapshot(style, None)
}

fn clock_window_url_with_snapshot(style: &ClockStyle, snapshot: Option<&TimeSnapshot>) -> String {
    #[cfg(windows)]
    {
        let _ = (style, snapshot);
        "agile-native://localhost/time/clock".into()
    }
    #[cfg(not(windows))]
    {
        let encode = |serialized: &str| {
            let mut encoded = String::with_capacity(serialized.len() * 3);
            for byte in serialized.bytes() {
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                    encoded.push(char::from(byte));
                } else {
                    encoded.push_str(&format!("%{byte:02X}"));
                }
            }
            encoded
        };
        let serialized_style = serde_json::to_string(style).unwrap_or_else(|_| "{}".into());
        let mut query = format!("style={}", encode(&serialized_style));
        if let Some(snapshot) = snapshot {
            let serialized_snapshot =
                serde_json::to_string(snapshot).unwrap_or_else(|_| "{}".into());
            query.push_str("&snapshot=");
            query.push_str(&encode(&serialized_snapshot));
        }
        format!("ui/clock.html?{query}")
    }
}

struct ClockWindowHandler {
    services: Arc<dyn HostServices>,
    plugin_id: sideweave_plugin_api::PluginId,
    engine: Arc<TimeEngine>,
    dispatcher: Arc<WindowDispatcher>,
}

impl WindowEventHandler for ClockWindowHandler {
    fn on_event(&self, event: WindowEvent) {
        match event {
            WindowEvent::NativeHandleAvailable { handle } => {
                #[cfg(windows)]
                {
                    let d_menu = Arc::clone(&self.dispatcher);
                    let d_toggle = Arc::clone(&self.dispatcher);
                    let d_reset = Arc::clone(&self.dispatcher);
                    let d_skip = Arc::clone(&self.dispatcher);

                    let callbacks = native_clock::NativeClockCallbacks {
                        on_menu_action: Arc::new(move |action| {
                            d_menu.send(WindowCmd::MenuAction(action));
                        }),
                        on_pomo_toggle: Arc::new(move || {
                            d_toggle.send(WindowCmd::PomoToggle);
                        }),
                        on_pomo_reset: Arc::new(move || {
                            d_reset.send(WindowCmd::PomoReset);
                        }),
                        on_pomo_skip: Arc::new(move || {
                            d_skip.send(WindowCmd::PomoSkip);
                        }),
                    };
                    let latest_style = self.engine.clock_style();
                    let latest_snapshot = self.engine.snapshot();
                    let _ = native_clock::attach(
                        CLOCK_WINDOW,
                        handle,
                        &latest_style,
                        &latest_snapshot,
                        callbacks,
                    );
                }
            }
            WindowEvent::VisibilityChanged { visible } => {
                #[cfg(windows)]
                native_clock::set_visible(CLOCK_WINDOW, visible);
            }
            WindowEvent::Moved { x, y } => {
                // Debounced in-memory position update (zero per-pixel disk writes).
                self.engine.schedule_position_save(x, y);
            }
            WindowEvent::Closed => {
                self.engine
                    .mark_clock_closed(self.services.as_ref(), &self.plugin_id);
            }
            WindowEvent::Resized { .. } => {}
        }
    }
}

#[cfg(windows)]
fn handle_clock_menu_action(
    services: &dyn HostServices,
    plugin_id: &sideweave_plugin_api::PluginId,
    engine: &TimeEngine,
    dispatcher: &WindowDispatcher,
    action: clock_menu::ClockMenuAction,
) {
    use clock_menu::ClockMenuAction;
    match action {
        ClockMenuAction::SetSkin(skin) => {
            let mut style = engine.clock_style();
            style.skin = skin.into();
            let _ = apply_clock_style(services, plugin_id, engine, dispatcher, style);
        }
        ClockMenuAction::ToggleSeconds => {
            let mut style = engine.clock_style();
            style.mini_time_format = if style.mini_time_format == "hms" {
                "hm".into()
            } else {
                "hms".into()
            };
            let _ = apply_clock_style(services, plugin_id, engine, dispatcher, style);
        }
        ClockMenuAction::ToggleVertical => {
            let mut style = engine.clock_style();
            style.mini_layout = if style.mini_layout == "vertical" {
                "horizontal".into()
            } else {
                "vertical".into()
            };
            let _ = apply_clock_style(services, plugin_id, engine, dispatcher, style);
        }
        ClockMenuAction::PomoToggle => {
            let snap = engine.pomo_toggle();
            broadcast_snapshot(services, plugin_id, &snap);
        }
        ClockMenuAction::PomoReset => {
            let snap = engine.pomo_reset();
            broadcast_snapshot(services, plugin_id, &snap);
        }
        ClockMenuAction::PomoSkip => {
            let snap = engine.pomo_skip();
            broadcast_snapshot(services, plugin_id, &snap);
        }
        ClockMenuAction::SetScale(scale) => {
            let mut style = engine.clock_style();
            style.scale = scale;
            let _ = apply_clock_style(services, plugin_id, engine, dispatcher, style);
        }
        ClockMenuAction::PinClickthrough => {
            let _ = apply_pinned(services, plugin_id, engine, dispatcher, true);
        }
        ClockMenuAction::ResetPosition => {
            let _ = reset_clock_position(services, plugin_id, engine, dispatcher);
        }
        ClockMenuAction::HideClock => {
            let _ = toggle_clock(services, plugin_id, engine, dispatcher);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_hover_preview, clock_window_url,
        model::{
            chinese_weekday, clock_size, format_remaining_cn, normalize_style, CountdownTimer,
            TimeState,
        },
        scheduler::{PomodoroRuntime, RuntimeState},
        ClockStyle,
    };
    use chrono::Local;

    #[test]
    fn default_clock_style_has_renderable_values() {
        let style = ClockStyle::default();
        assert_eq!(style.skin, "mini");
        assert_eq!(style.scale, 1.0);
        assert_eq!(style.pomo_work_min, 25);
        assert_eq!(style.pomo_break_min, 5);
        assert_eq!(style.font_weight, 500);
        assert_eq!(style.theme_mode, "auto");
    }

    #[test]
    fn invalid_style_values_are_normalized() {
        let style = normalize_style(ClockStyle {
            background_opacity: 0.0,
            content_opacity: 0.0,
            scale: 0.0,
            color: String::new(),
            pos_x: None,
            pos_y: None,
            clock_visible: true,
            skin: String::new(),
            mini_time_format: String::new(),
            mini_layout: String::new(),
            font_weight: 900,
            pomo_work_min: 0,
            pomo_break_min: 0,
            pinned: true,
            theme_mode: "bogus".into(),
        });
        assert_eq!(style.skin, "mini");
        assert_eq!(style.mini_time_format, "hm");
        assert_eq!(style.mini_layout, "horizontal");
        assert_eq!(style.scale, 0.4);
        assert_eq!(style.background_opacity, 0.0);
        assert_eq!(style.content_opacity, 0.1);
        assert_eq!(style.font_weight, 500);
        assert_eq!(style.theme_mode, "auto");
        assert!(style.clock_visible);
        assert!(style.pinned);
    }

    #[test]
    fn card_skin_has_valid_size() {
        let style = ClockStyle {
            skin: "card".into(),
            mini_time_format: "hms".into(),
            ..ClockStyle::default()
        };
        let (w, h) = clock_size(&style);
        assert!(w >= 200.0 && h >= 86.0);
    }

    #[test]
    fn clock_window_url_is_native_on_windows() {
        let style = ClockStyle::default();
        let url = clock_window_url(&style);
        #[cfg(windows)]
        assert_eq!(url, "agile-native://localhost/time/clock");
        #[cfg(not(windows))]
        assert!(url.starts_with("ui/clock.html?style="));
    }

    #[test]
    fn pomodoro_and_timer_wall_clock_remaining_is_accurate() {
        let mut pomo = PomodoroRuntime::new(25);
        pomo.running = true;
        pomo.target_end_unix = Some(1_000 + 120);
        assert_eq!(pomo.effective_remaining(1_030), 90);
        assert_eq!(pomo.effective_remaining(1_200), 0);

        let timer = CountdownTimer {
            id: "t1".into(),
            label: "泡茶".into(),
            total_secs: 180,
            remaining_secs: 180,
            running: true,
            target_end_unix: Some(2_000 + 180),
        };
        assert_eq!(timer.effective_remaining(2_050), 130);
        assert_eq!(chinese_weekday(0), "星期日");
        assert_eq!(format_remaining_cn(3_665), "1小时 1分");
    }

    #[test]
    fn hover_preview_exposes_primary_unpin_action_when_pinned() {
        let mut state = TimeState::default();
        state.clock_style.clock_visible = true;
        state.clock_style.pinned = true;
        let mut rt = RuntimeState::from_persisted(state);
        rt.pomodoro.running = true;
        rt.pomodoro.target_end_unix = Some(Local::now().timestamp() + 600);
        let snap = rt.build_snapshot(Local::now());
        let preview = build_hover_preview(&snap);
        assert_eq!(preview["status"], "busy");
        assert!(preview["progress"].is_object());
        let actions = preview["actions"].as_array().expect("actions array");
        assert!(actions
            .iter()
            .any(|a| a["id"] == "toggle_pinned" && a["label"] == "取消固定穿透" && a["primary"] == true));
    }
}
