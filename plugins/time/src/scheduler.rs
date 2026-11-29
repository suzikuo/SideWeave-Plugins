use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local, Timelike};
use serde_json::{json, Value};
use sideweave_plugin_api::{PluginEvent, PluginId};
use sideweave_plugin_sdk::{
    DesktopNotificationKind, DesktopNotificationOptions, HostError, HostServices,
};

use crate::model::{
    alarm_due_key, alarm_notification_content, compute_next_alarm, normalize_alarm,
    normalize_state, normalize_style, today_date_key, Alarm, AlarmRule, ClockStyle,
    CountdownTimer, NextAlarm, NotificationMethod, PomodoroSnapshot, TimeSnapshot, TimeState,
    ALARM_WARNING_SECS, MAX_TIMERS, STATE_KEY,
};

#[derive(Debug, Clone)]
pub struct PomodoroRuntime {
    pub phase_work: bool,
    pub remaining_secs: u32,
    pub total_secs: u32,
    pub running: bool,
    pub target_end_unix: Option<i64>,
}

impl PomodoroRuntime {
    pub fn new(work_min: u32) -> Self {
        let total = work_min.clamp(5, 90) * 60;
        Self {
            phase_work: true,
            remaining_secs: total,
            total_secs: total,
            running: false,
            target_end_unix: None,
        }
    }

    pub fn effective_remaining(&self, now_unix: i64) -> u32 {
        if self.running {
            if let Some(end) = self.target_end_unix {
                return (end - now_unix).max(0) as u32;
            }
        }
        self.remaining_secs
    }

    pub fn snapshot(&self, now_unix: i64, rounds_today: u32) -> PomodoroSnapshot {
        PomodoroSnapshot {
            phase: if self.phase_work {
                "work".into()
            } else {
                "break".into()
            },
            remaining_secs: self.effective_remaining(now_unix),
            total_secs: self.total_secs.max(1),
            running: self.running,
            rounds_today,
        }
    }
}

pub struct RuntimeState {
    pub persisted: TimeState,
    pub pomodoro: PomodoroRuntime,
    pub last_fired: HashMap<String, String>,
    pub dirty_pos_deadline: Option<Instant>,
    pub stopped: bool,
}

impl RuntimeState {
    pub fn from_persisted(state: TimeState) -> Self {
        let pomo = PomodoroRuntime::new(state.clock_style.pomo_work_min);
        Self {
            persisted: state,
            pomodoro: pomo,
            last_fired: HashMap::new(),
            dirty_pos_deadline: None,
            stopped: false,
        }
    }

    pub fn ensure_today(&mut self, now: DateTime<Local>) {
        let today = today_date_key(now);
        if self.persisted.pomo_rounds_date != today {
            self.persisted.pomo_rounds_date = today;
            self.persisted.pomo_rounds_today = 0;
        }
    }

    pub fn build_snapshot(&self, now: DateTime<Local>) -> TimeSnapshot {
        let now_unix = now.timestamp();
        let next = compute_next_alarm(&self.persisted.alarms, now);
        let timers = self
            .persisted
            .timers
            .iter()
            .map(|t| {
                let mut cloned = t.clone();
                cloned.remaining_secs = t.effective_remaining(now_unix);
                cloned
            })
            .collect();
        TimeSnapshot {
            now_local: now.to_rfc3339(),
            hour: now.hour() as u8,
            minute: now.minute() as u8,
            second: now.second() as u8,
            weekday: now.weekday().num_days_from_sunday() as u8,
            alarms: self.persisted.alarms.clone(),
            next,
            notification_method: self.persisted.notification_method,
            notification_duration_secs: self.persisted.notification_duration_secs,
            alarm_clock_flash_enabled: self.persisted.alarm_clock_flash_enabled,
            clock_style: self.persisted.clock_style.clone(),
            pomodoro: self
                .pomodoro
                .snapshot(now_unix, self.persisted.pomo_rounds_today),
            timers,
        }
    }
}

pub struct TimeEngine {
    pub inner: Arc<Mutex<RuntimeState>>,
    pub wake: Arc<Condvar>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for TimeEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TimeEngine {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RuntimeState::from_persisted(TimeState::default()))),
            wake: Arc::new(Condvar::new()),
            worker: Mutex::new(None),
        }
    }

    pub fn load_from_storage(&self, services: &dyn HostServices, plugin_id: &PluginId) -> TimeState {
        let now = Local::now();
        let loaded = services
            .storage()
            .get(plugin_id, STATE_KEY)
            .ok()
            .flatten()
            .and_then(|value| serde_json::from_str::<TimeState>(&value).ok())
            .unwrap_or_default();
        let normalized = normalize_state(loaded, now);
        if let Ok(mut guard) = self.inner.lock() {
            let work_min = normalized.clock_style.pomo_work_min;
            guard.persisted = normalized.clone();
            guard.pomodoro = PomodoroRuntime::new(work_min);
            guard.dirty_pos_deadline = None;
        }
        normalized
    }

    pub fn persist_state(
        services: &dyn HostServices,
        plugin_id: &PluginId,
        state: &TimeState,
    ) -> Result<(), String> {
        let serialized = serde_json::to_string(state).map_err(|e| e.to_string())?;
        services
            .storage()
            .set(plugin_id, STATE_KEY, &serialized)
            .map_err(|e| e.message)
    }

    pub fn start(&self, services: Arc<dyn HostServices>, plugin_id: PluginId) {
        self.stop();
        if let Ok(mut guard) = self.inner.lock() {
            guard.stopped = false;
        }
        let inner = Arc::clone(&self.inner);
        let wake = Arc::clone(&self.wake);
        let handle = thread::spawn(move || {
            scheduler_loop(services, plugin_id, inner, wake);
        });
        if let Ok(mut slot) = self.worker.lock() {
            *slot = Some(handle);
        }
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.stopped = true;
        }
        self.wake.notify_all();
        if let Ok(mut slot) = self.worker.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn notify_wake(&self) {
        self.wake.notify_all();
    }

    pub fn snapshot(&self) -> TimeSnapshot {
        let now = Local::now();
        let mut guard = self.inner.lock().unwrap();
        guard.ensure_today(now);
        guard.build_snapshot(now)
    }

    pub fn clock_style(&self) -> ClockStyle {
        self.inner.lock().unwrap().persisted.clock_style.clone()
    }

    pub fn schedule_position_save(&self, x: i32, y: i32) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.persisted.clock_style.pos_x = Some(x);
            guard.persisted.clock_style.pos_y = Some(y);
            guard.dirty_pos_deadline = Some(Instant::now() + Duration::from_millis(400));
        }
        self.wake.notify_all();
    }

    pub fn mark_clock_closed(&self, services: &dyn HostServices, plugin_id: &PluginId) {
        let state_to_save = if let Ok(mut guard) = self.inner.lock() {
            guard.persisted.clock_style.clock_visible = false;
            guard.dirty_pos_deadline = None;
            Some(guard.persisted.clone())
        } else {
            None
        };
        if let Some(state) = state_to_save {
            let _ = Self::persist_state(services, plugin_id, &state);
        }
    }

    pub fn update_clock_style(
        &self,
        services: &dyn HostServices,
        plugin_id: &PluginId,
        mut style: ClockStyle,
    ) -> Result<(ClockStyle, TimeSnapshot), String> {
        let now = Local::now();
        let (final_style, persisted_clone, snap) = {
            let mut guard = self.inner.lock().unwrap();
            let old = guard.persisted.clock_style.clone();
            style = normalize_style(style);
            style.pos_x = old.pos_x;
            style.pos_y = old.pos_y;
            style.clock_visible = old.clock_visible;
            style.pinned = old.pinned;
            let work_changed = style.pomo_work_min != old.pomo_work_min;
            let break_changed = style.pomo_break_min != old.pomo_break_min;
            guard.persisted.clock_style = style.clone();
            if !guard.pomodoro.running {
                if guard.pomodoro.phase_work && work_changed {
                    let secs = style.pomo_work_min * 60;
                    guard.pomodoro.total_secs = secs;
                    guard.pomodoro.remaining_secs = secs;
                } else if !guard.pomodoro.phase_work && break_changed {
                    let secs = style.pomo_break_min * 60;
                    guard.pomodoro.total_secs = secs;
                    guard.pomodoro.remaining_secs = secs;
                }
            }
            let persisted = guard.persisted.clone();
            let snap = guard.build_snapshot(now);
            (style, persisted, snap)
        };
        Self::persist_state(services, plugin_id, &persisted_clone)?;
        self.wake.notify_all();
        Ok((final_style, snap))
    }

    pub fn pomo_toggle(&self) -> TimeSnapshot {
        let now = Local::now();
        let now_unix = now.timestamp();
        let snap = {
            let mut guard = self.inner.lock().unwrap();
            guard.ensure_today(now);
            if guard.pomodoro.running {
                let rem = guard.pomodoro.effective_remaining(now_unix);
                guard.pomodoro.remaining_secs = rem;
                guard.pomodoro.running = false;
                guard.pomodoro.target_end_unix = None;
            } else {
                if guard.pomodoro.remaining_secs == 0 {
                    let mins = if guard.pomodoro.phase_work {
                        guard.persisted.clock_style.pomo_work_min
                    } else {
                        guard.persisted.clock_style.pomo_break_min
                    };
                    let secs = mins.max(1) * 60;
                    guard.pomodoro.total_secs = secs;
                    guard.pomodoro.remaining_secs = secs;
                }
                guard.pomodoro.running = true;
                guard.pomodoro.target_end_unix =
                    Some(now_unix + i64::from(guard.pomodoro.remaining_secs));
            }
            guard.build_snapshot(now)
        };
        self.wake.notify_all();
        snap
    }

    pub fn pomo_reset(&self) -> TimeSnapshot {
        let now = Local::now();
        let snap = {
            let mut guard = self.inner.lock().unwrap();
            let secs = guard.persisted.clock_style.pomo_work_min.max(1) * 60;
            guard.pomodoro = PomodoroRuntime {
                phase_work: true,
                remaining_secs: secs,
                total_secs: secs,
                running: false,
                target_end_unix: None,
            };
            guard.build_snapshot(now)
        };
        self.wake.notify_all();
        snap
    }

    pub fn pomo_skip(&self) -> TimeSnapshot {
        let now = Local::now();
        let snap = {
            let mut guard = self.inner.lock().unwrap();
            guard.pomodoro.phase_work = !guard.pomodoro.phase_work;
            let mins = if guard.pomodoro.phase_work {
                guard.persisted.clock_style.pomo_work_min
            } else {
                guard.persisted.clock_style.pomo_break_min
            };
            let secs = mins.max(1) * 60;
            guard.pomodoro.total_secs = secs;
            guard.pomodoro.remaining_secs = secs;
            guard.pomodoro.running = false;
            guard.pomodoro.target_end_unix = None;
            guard.build_snapshot(now)
        };
        self.wake.notify_all();
        snap
    }

    pub fn timer_start(
        &self,
        services: &dyn HostServices,
        plugin_id: &PluginId,
        id: Option<String>,
        label: String,
        total_secs: u32,
    ) -> Result<TimeSnapshot, String> {
        let now = Local::now();
        let now_unix = now.timestamp();
        let total = total_secs.clamp(5, 24 * 3600);
        let (persisted, snap) = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(existing_id) = id {
                if let Some(timer) = guard
                    .persisted
                    .timers
                    .iter_mut()
                    .find(|t| t.id == existing_id)
                {
                    if timer.running {
                        timer.remaining_secs = timer.effective_remaining(now_unix);
                        timer.running = false;
                        timer.target_end_unix = None;
                    } else {
                        if timer.remaining_secs == 0 {
                            timer.remaining_secs = timer.total_secs;
                        }
                        timer.running = true;
                        timer.target_end_unix = Some(now_unix + i64::from(timer.remaining_secs));
                    }
                } else {
                    return Err("倒计时不存在".into());
                }
            } else {
                if guard.persisted.timers.len() >= MAX_TIMERS {
                    // Evict oldest paused timer if full
                    if let Some(pos) = guard.persisted.timers.iter().position(|t| !t.running) {
                        guard.persisted.timers.remove(pos);
                    } else {
                        return Err(format!("最多同时保存 {MAX_TIMERS} 个倒计时"));
                    }
                }
                let trimmed = label.trim();
                let final_label = if trimmed.is_empty() {
                    if total >= 60 && total % 60 == 0 {
                        format!("{} 分钟倒计时", total / 60)
                    } else {
                        format!("{total} 秒倒计时")
                    }
                } else {
                    trimmed.chars().take(40).collect()
                };
                guard.persisted.timers.insert(
                    0,
                    CountdownTimer {
                        id: uuid::Uuid::new_v4().to_string(),
                        label: final_label,
                        total_secs: total,
                        remaining_secs: total,
                        running: true,
                        target_end_unix: Some(now_unix + i64::from(total)),
                    },
                );
            }
            (guard.persisted.clone(), guard.build_snapshot(now))
        };
        Self::persist_state(services, plugin_id, &persisted)?;
        self.wake.notify_all();
        Ok(snap)
    }

    pub fn timer_reset(
        &self,
        services: &dyn HostServices,
        plugin_id: &PluginId,
        id: &str,
    ) -> Result<TimeSnapshot, String> {
        let now = Local::now();
        let (persisted, snap) = {
            let mut guard = self.inner.lock().unwrap();
            let timer = guard
                .persisted
                .timers
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| "倒计时不存在".to_string())?;
            timer.running = false;
            timer.target_end_unix = None;
            timer.remaining_secs = timer.total_secs;
            (guard.persisted.clone(), guard.build_snapshot(now))
        };
        Self::persist_state(services, plugin_id, &persisted)?;
        self.wake.notify_all();
        Ok(snap)
    }

    pub fn timer_remove(
        &self,
        services: &dyn HostServices,
        plugin_id: &PluginId,
        id: &str,
    ) -> Result<TimeSnapshot, String> {
        let now = Local::now();
        let (persisted, snap) = {
            let mut guard = self.inner.lock().unwrap();
            let before = guard.persisted.timers.len();
            guard.persisted.timers.retain(|t| t.id != id);
            if guard.persisted.timers.len() == before {
                return Err("倒计时不存在".into());
            }
            (guard.persisted.clone(), guard.build_snapshot(now))
        };
        Self::persist_state(services, plugin_id, &persisted)?;
        self.wake.notify_all();
        Ok(snap)
    }
}

pub fn notify_with_settings(
    services: &dyn HostServices,
    plugin_id: &PluginId,
    method: NotificationMethod,
    duration_secs: u32,
    notification: &DesktopNotificationOptions,
) -> Result<(), HostError> {
    let duration_ms = u64::from(duration_secs.clamp(3, 60)) * 1_000;
    let notification = notification.clone().with_duration_ms(duration_ms);
    match method {
        NotificationMethod::Native => services
            .notification()
            .notify(&notification.title, &notification.body),
        NotificationMethod::Desktop => services
            .notification()
            .show_desktop_for_plugin(plugin_id, &notification),
        NotificationMethod::Sidebar => services
            .notification()
            .show_sidebar_for_plugin(plugin_id, &notification),
    }
}

fn compute_wait_duration(guard: &RuntimeState, now: DateTime<Local>) -> Duration {
    let now_unix = now.timestamp();
    let subsec_ms = u64::from(now.timestamp_subsec_millis());
    let mut min_ms: u64 = 60_000; // Fallback 60s handles OS clock/sleep drift with ~0% CPU

    if let Some(deadline) = guard.dirty_pos_deadline {
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        min_ms = min_ms.min(rem.max(10));
    }

    if guard.pomodoro.running {
        if let Some(end) = guard.pomodoro.target_end_unix {
            let rem_secs = (end - now_unix).max(0) as u64;
            let delay = if rem_secs == 0 {
                50
            } else {
                rem_secs.saturating_mul(1000).saturating_sub(subsec_ms).max(50)
            };
            min_ms = min_ms.min(delay);
        }
    }

    for timer in &guard.persisted.timers {
        if timer.running {
            if let Some(end) = timer.target_end_unix {
                let rem_secs = (end - now_unix).max(0) as u64;
                let delay = if rem_secs == 0 {
                    50
                } else {
                    rem_secs.saturating_mul(1000).saturating_sub(subsec_ms).max(50)
                };
                min_ms = min_ms.min(delay);
            }
        }
    }

    if let Some(NextAlarm { at_secs, .. }) = compute_next_alarm(&guard.persisted.alarms, now) {
        let delta_secs = at_secs - now_unix;
        if delta_secs <= 0 {
            min_ms = min_ms.min(50);
        } else {
            // Wake cleanly at the 5-minute warning boundary AND at the exact fire second.
            let warning_delta = delta_secs - ALARM_WARNING_SECS;
            let next_target_secs = if warning_delta > 0 {
                warning_delta.min(delta_secs)
            } else {
                delta_secs
            } as u64;
            let delay = next_target_secs
                .saturating_mul(1000)
                .saturating_sub(subsec_ms)
                .max(50);
            min_ms = min_ms.min(delay);
        }
    }

    Duration::from_millis(min_ms.clamp(25, 60_000))
}

struct PendingNotification {
    title: String,
    body: String,
    flash: bool,
    alarm_payload: Option<Value>,
}

fn scheduler_loop(
    services: Arc<dyn HostServices>,
    plugin_id: PluginId,
    inner: Arc<Mutex<RuntimeState>>,
    wake: Arc<Condvar>,
) {
    loop {
        let now = Local::now();
        let now_unix = now.timestamp();
        let mut persist_needed = false;
        let mut state_to_persist: Option<TimeState> = None;
        let mut snapshot_to_sync: Option<TimeSnapshot> = None;
        let mut notifications: Vec<PendingNotification> = Vec::new();
        let (method, duration_secs, flash_enabled);
        let wait_duration;

        {
            let mut guard = match inner.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            if guard.stopped {
                break;
            }
            guard.ensure_today(now);

            // 1. Flush debounced floating clock position
            if let Some(deadline) = guard.dirty_pos_deadline {
                if Instant::now() >= deadline {
                    guard.dirty_pos_deadline = None;
                    persist_needed = true;
                }
            }

            // 2. Advance running Pomodoro
            if guard.pomodoro.running {
                let rem = guard.pomodoro.effective_remaining(now_unix);
                guard.pomodoro.remaining_secs = rem;
                if rem == 0 {
                    let finished_work = guard.pomodoro.phase_work;
                    guard.pomodoro.phase_work = !finished_work;
                    if finished_work {
                        guard.persisted.pomo_rounds_today =
                            guard.persisted.pomo_rounds_today.saturating_add(1);
                        persist_needed = true;
                    }
                    let next_mins = if guard.pomodoro.phase_work {
                        guard.persisted.clock_style.pomo_work_min
                    } else {
                        guard.persisted.clock_style.pomo_break_min
                    };
                    let next_secs = next_mins.max(1) * 60;
                    guard.pomodoro.total_secs = next_secs;
                    guard.pomodoro.remaining_secs = next_secs;
                    // Auto-continue next phase cleanly
                    guard.pomodoro.target_end_unix = Some(now_unix + i64::from(next_secs));
                    let body = if finished_work {
                        "专注时间结束，开始休息一下吧。"
                    } else {
                        "休息时间结束，开始新一轮专注吧。"
                    };
                    notifications.push(PendingNotification {
                        title: "番茄钟".into(),
                        body: body.into(),
                        flash: true,
                        alarm_payload: None,
                    });
                    snapshot_to_sync = Some(guard.build_snapshot(now));
                }
            }

            // 3. Advance running Countdown Timers
            let mut timer_completed = false;
            for timer in &mut guard.persisted.timers {
                if !timer.running {
                    continue;
                }
                let rem = timer.effective_remaining(now_unix);
                timer.remaining_secs = rem;
                if rem == 0 {
                    timer.running = false;
                    timer.target_end_unix = None;
                    timer.remaining_secs = timer.total_secs;
                    timer_completed = true;
                    persist_needed = true;
                    notifications.push(PendingNotification {
                        title: "倒计时结束".into(),
                        body: format!("「{}」时间到了。", timer.label),
                        flash: true,
                        alarm_payload: Some(json!({ "id": timer.id, "label": timer.label })),
                    });
                }
            }
            if timer_completed {
                snapshot_to_sync = Some(guard.build_snapshot(now));
            }

            // 4. Evaluate due Alarms
            let mut fired_alarms: Vec<(Alarm, String)> = Vec::new();
            let runtime_ref = &mut *guard;
            for alarm in &mut runtime_ref.persisted.alarms {
                if let Some(occurrence_key) = alarm_due_key(alarm, now) {
                    if runtime_ref.last_fired.get(&alarm.id).map(String::as_str)
                        == Some(occurrence_key.as_str())
                    {
                        continue;
                    }
                    *alarm = normalize_alarm(alarm.clone());
                    match &mut alarm.rule {
                        AlarmRule::Time { weekdays, .. } if weekdays.is_empty() => {
                            alarm.enabled = false;
                        }
                        AlarmRule::Interval {
                            interval_minutes,
                            next_fire_at_secs,
                            ..
                        } => {
                            let interval_secs = i64::from((*interval_minutes).max(1)) * 60;
                            let elapsed = now_unix.saturating_sub(*next_fire_at_secs);
                            let steps = elapsed.div_euclid(interval_secs).saturating_add(1);
                            *next_fire_at_secs = (*next_fire_at_secs)
                                .saturating_add(steps.saturating_mul(interval_secs));
                        }
                        _ => {}
                    }
                    fired_alarms.push((alarm.clone(), occurrence_key));
                    persist_needed = true;
                }
            }
            if !fired_alarms.is_empty() {
                for (alarm, occurrence_key) in fired_alarms {
                    guard.last_fired.insert(alarm.id.clone(), occurrence_key);
                    let (title, body) = alarm_notification_content(&alarm, now);
                    notifications.push(PendingNotification {
                        title,
                        body,
                        flash: guard.persisted.alarm_clock_flash_enabled,
                        alarm_payload: Some(json!({ "id": alarm.id, "label": alarm.label })),
                    });
                }
                snapshot_to_sync = Some(guard.build_snapshot(now));
            }

            method = guard.persisted.notification_method;
            duration_secs = guard.persisted.notification_duration_secs;
            flash_enabled = guard.persisted.alarm_clock_flash_enabled;

            if persist_needed {
                state_to_persist = Some(guard.persisted.clone());
            }
            wait_duration = compute_wait_duration(&guard, now);
        }

        // Perform storage/notification/event side effects OUTSIDE the mutex!
        if let Some(state) = state_to_persist {
            if let Err(err) = TimeEngine::persist_state(services.as_ref(), &plugin_id, &state) {
                eprintln!("[time] failed to persist state: {err}");
            }
        }

        for item in notifications {
            let opts = DesktopNotificationOptions::new(item.title, item.body)
                .with_kind(DesktopNotificationKind::Alarm);
            if let Err(err) =
                notify_with_settings(services.as_ref(), &plugin_id, method, duration_secs, &opts)
            {
                eprintln!("[time] failed to send notification: {}", err.message);
            }
            if let Some(payload) = item.alarm_payload {
                let _ = services.events().publish(PluginEvent {
                    plugin_id: plugin_id.clone(),
                    topic: "time.alarm".into(),
                    payload: payload.clone(),
                });
                crate::sync_clock_alarm(services.as_ref(), payload, item.flash && flash_enabled);
            } else if item.flash && flash_enabled {
                crate::sync_clock_alarm(services.as_ref(), json!({}), true);
            }
        }

        if let Some(snap) = snapshot_to_sync {
            crate::sync_clock_snapshot(services.as_ref(), &snap);
            let _ = services.events().publish(PluginEvent {
                plugin_id: plugin_id.clone(),
                topic: "time.state".into(),
                payload: json!(snap),
            });
        }

        // Sleep until next exact deadline or explicit wakeup (zero 1Hz polling!)
        let guard = match inner.lock() {
            Ok(g) => g,
            Err(_) => break,
        };
        if guard.stopped {
            break;
        }
        let _ = wake.wait_timeout(guard, wait_duration);
    }
}

pub fn sync_windows_theme_is_dark() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        };
        let subkey: Vec<u16> =
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
                .encode_utf16()
                .collect();
        let value_name: Vec<u16> = "AppsUseLightTheme\0".encode_utf16().collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
                let mut data: u32 = 0;
                let mut size = std::mem::size_of::<u32>() as u32;
                let status = RegQueryValueExW(
                    hkey,
                    value_name.as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut data as *mut u32 as *mut u8,
                    &mut size,
                );
                let _ = RegCloseKey(hkey);
                if status == 0 {
                    return data == 0;
                }
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        true
    }
}
