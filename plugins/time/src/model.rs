use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveTime, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

pub const PLUGIN_ID: &str = "time";
pub const STATE_KEY: &str = "state";
pub const CLOCK_WINDOW: &str = "clock";
pub const ALARM_WARNING_SECS: i64 = 5 * 60;
pub const DEFAULT_NOTIFICATION_DURATION_SECS: u32 = 12;
pub const MIN_NOTIFICATION_DURATION_SECS: u32 = 3;
pub const MAX_NOTIFICATION_DURATION_SECS: u32 = 60;
pub const MAX_ALARM_INTERVAL_MINUTES: u32 = 10_080;
pub const DEFAULT_INTERVAL_MESSAGE: &str = "时间到了，休息一下吧。";
pub const MAX_TIMERS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alarm {
    pub id: String,
    pub label: String,
    pub rule: AlarmRule,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AlarmRule {
    Time {
        hour: u8,
        minute: u8,
        weekdays: Vec<u8>,
    },
    Interval {
        interval_minutes: u32,
        next_fire_at_secs: i64,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlarmInput {
    pub label: String,
    pub rule: AlarmRule,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ClockStyle {
    pub background_opacity: f64,
    pub content_opacity: f64,
    pub scale: f64,
    pub color: String,
    pub pos_x: Option<i32>,
    pub pos_y: Option<i32>,
    pub clock_visible: bool,
    /// Floating clock skin: "mini" | "card" | "pomodoro"
    pub skin: String,
    /// Time format for mini/card: "hm" | "hms"
    pub mini_time_format: String,
    /// Layout for mini: "horizontal" | "vertical"
    pub mini_layout: String,
    /// Digit weight: 400 | 500 | 700
    pub font_weight: u16,
    pub pomo_work_min: u32,
    pub pomo_break_min: u32,
    /// Click-through + locked position
    pub pinned: bool,
    /// Native clock & menu theme: "auto" | "dark" | "light"
    pub theme_mode: String,
}

impl Default for ClockStyle {
    fn default() -> Self {
        Self {
            background_opacity: 0.86,
            content_opacity: 1.0,
            scale: 1.0,
            color: "accent".into(),
            pos_x: None,
            pos_y: None,
            clock_visible: false,
            skin: "mini".into(),
            mini_time_format: "hm".into(),
            mini_layout: "horizontal".into(),
            font_weight: 500,
            pomo_work_min: 25,
            pomo_break_min: 5,
            pinned: false,
            theme_mode: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotificationMethod {
    Native,
    Desktop,
    Sidebar,
}

impl Default for NotificationMethod {
    fn default() -> Self {
        Self::Sidebar
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NextAlarm {
    pub alarm_id: String,
    pub at_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PomodoroSnapshot {
    /// "work" | "break"
    pub phase: String,
    pub remaining_secs: u32,
    pub total_secs: u32,
    pub running: bool,
    pub rounds_today: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CountdownTimer {
    pub id: String,
    pub label: String,
    pub total_secs: u32,
    pub remaining_secs: u32,
    pub running: bool,
    #[serde(default)]
    pub target_end_unix: Option<i64>,
}

impl CountdownTimer {
    pub fn effective_remaining(&self, now_unix: i64) -> u32 {
        if self.running {
            if let Some(end) = self.target_end_unix {
                return (end - now_unix).max(0) as u32;
            }
        }
        self.remaining_secs
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeSnapshot {
    pub now_local: String,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub weekday: u8,
    pub alarms: Vec<Alarm>,
    pub next: Option<NextAlarm>,
    pub notification_method: NotificationMethod,
    pub notification_duration_secs: u32,
    pub alarm_clock_flash_enabled: bool,
    pub clock_style: ClockStyle,
    pub pomodoro: PomodoroSnapshot,
    pub timers: Vec<CountdownTimer>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeState {
    pub alarms: Vec<Alarm>,
    pub clock_style: ClockStyle,
    pub notification_method: NotificationMethod,
    pub notification_duration_secs: u32,
    pub alarm_clock_flash_enabled: bool,
    pub pomo_rounds_today: u32,
    pub pomo_rounds_date: String,
    pub timers: Vec<CountdownTimer>,
}

impl Default for TimeState {
    fn default() -> Self {
        Self {
            alarms: Vec::new(),
            clock_style: ClockStyle::default(),
            notification_method: NotificationMethod::default(),
            notification_duration_secs: DEFAULT_NOTIFICATION_DURATION_SECS,
            alarm_clock_flash_enabled: true,
            pomo_rounds_today: 0,
            pomo_rounds_date: today_date_key(Local::now()),
            timers: Vec::new(),
        }
    }
}

pub fn today_date_key(now: DateTime<Local>) -> String {
    now.format("%Y-%m-%d").to_string()
}

pub fn chinese_weekday(weekday_from_sunday: u8) -> &'static str {
    match weekday_from_sunday {
        0 => "星期日",
        1 => "星期一",
        2 => "星期二",
        3 => "星期三",
        4 => "星期四",
        5 => "星期五",
        6 => "星期六",
        _ => "",
    }
}

pub fn normalize_state(mut state: TimeState, now: DateTime<Local>) -> TimeState {
    state.alarms = state.alarms.into_iter().map(normalize_alarm).collect();
    state.clock_style = normalize_style(state.clock_style);
    state.notification_duration_secs = state
        .notification_duration_secs
        .clamp(MIN_NOTIFICATION_DURATION_SECS, MAX_NOTIFICATION_DURATION_SECS);
    let today = today_date_key(now);
    if state.pomo_rounds_date != today {
        state.pomo_rounds_date = today;
        state.pomo_rounds_today = 0;
    }
    let now_unix = now.timestamp();
    state.timers.truncate(MAX_TIMERS);
    for timer in &mut state.timers {
        timer.total_secs = timer.total_secs.clamp(5, 24 * 3600);
        if timer.running {
            let rem = timer.effective_remaining(now_unix);
            if rem == 0 {
                timer.running = false;
                timer.target_end_unix = None;
                timer.remaining_secs = timer.total_secs;
            } else {
                timer.remaining_secs = rem;
            }
        } else {
            timer.target_end_unix = None;
            timer.remaining_secs = timer.remaining_secs.min(timer.total_secs);
        }
    }
    state
}

pub fn normalize_style(mut style: ClockStyle) -> ClockStyle {
    style.background_opacity = if style.background_opacity.is_finite() {
        style.background_opacity.clamp(0.0, 1.0)
    } else {
        0.86
    };
    style.content_opacity = if style.content_opacity.is_finite() {
        style.content_opacity.clamp(0.1, 1.0)
    } else {
        1.0
    };
    style.scale = if style.scale.is_finite() {
        style.scale.clamp(0.4, 2.0)
    } else {
        1.0
    };
    style.color = if style.color.trim().is_empty() {
        "accent".into()
    } else {
        style.color.trim().to_string()
    };
    style.skin = match style.skin.as_str() {
        "pomodoro" => "pomodoro".into(),
        "card" => "card".into(),
        _ => "mini".into(),
    };
    style.mini_time_format = match style.mini_time_format.as_str() {
        "hms" => "hms".into(),
        _ => "hm".into(),
    };
    style.mini_layout = match style.mini_layout.as_str() {
        "vertical" => "vertical".into(),
        _ => "horizontal".into(),
    };
    style.font_weight = match style.font_weight {
        400 => 400,
        700 => 700,
        _ => 500,
    };
    style.pomo_work_min = style.pomo_work_min.clamp(5, 90);
    style.pomo_break_min = style.pomo_break_min.clamp(1, 30);
    style.theme_mode = match style.theme_mode.as_str() {
        "dark" => "dark".into(),
        "light" => "light".into(),
        _ => "auto".into(),
    };
    style
}

pub fn clock_size(style: &ClockStyle) -> (f64, f64) {
    let scale = style.scale.clamp(0.4, 2.0);
    match style.skin.as_str() {
        "mini" => {
            let (width, height) =
                match (style.mini_layout.as_str(), style.mini_time_format.as_str()) {
                    ("vertical", "hms") => (108.0, 196.0),
                    ("vertical", _) => (108.0, 128.0),
                    (_, "hms") => (272.0, 76.0),
                    _ => (208.0, 76.0),
                };
            (width * scale, height * scale)
        }
        "card" => {
            let width = if style.mini_time_format == "hms" {
                278.0
            } else {
                232.0
            };
            ((width * scale).max(168.0), (112.0 * scale).max(86.0))
        }
        "pomodoro" => ((336.0 * scale).max(204.0), (156.0 * scale).max(114.0)),
        _ => (240.0 * scale, 112.0 * scale),
    }
}

pub fn validate_alarm(input: &AlarmInput) -> Result<(), String> {
    if input.label.chars().count() > 100 {
        return Err("标签过长".into());
    }
    match &input.rule {
        AlarmRule::Time {
            hour,
            minute,
            weekdays,
        } => {
            if *hour > 23 || *minute > 59 {
                return Err("时间无效".into());
            }
            if weekdays.iter().any(|day| *day > 6) {
                return Err("重复日期无效".into());
            }
        }
        AlarmRule::Interval {
            interval_minutes,
            next_fire_at_secs,
            message,
        } => {
            if !(1..=MAX_ALARM_INTERVAL_MINUTES).contains(interval_minutes) {
                return Err(format!("间隔需设置为 1 到 {MAX_ALARM_INTERVAL_MINUTES} 分钟"));
            }
            if input.enabled && *next_fire_at_secs <= Local::now().timestamp() {
                return Err("下一次提醒时间必须晚于当前时间".into());
            }
            if message.chars().count() > 100 {
                return Err("提醒内容不能超过 100 个字符".into());
            }
        }
    }
    Ok(())
}

pub fn normalize_alarm(alarm: Alarm) -> Alarm {
    alarm_from_input(
        alarm.id,
        AlarmInput {
            label: alarm.label,
            rule: alarm.rule,
            enabled: alarm.enabled,
        },
    )
}

pub fn alarm_from_input(id: String, input: AlarmInput) -> Alarm {
    let rule = normalize_alarm_rule(input.rule);
    Alarm {
        id,
        label: normalize_alarm_label(&input.label),
        rule,
        enabled: input.enabled,
    }
}

fn normalize_alarm_rule(rule: AlarmRule) -> AlarmRule {
    match rule {
        AlarmRule::Time {
            hour,
            minute,
            mut weekdays,
        } => {
            weekdays.retain(|day| *day <= 6);
            AlarmRule::Time {
                hour: hour.min(23),
                minute: minute.min(59),
                weekdays: normalize_weekdays(weekdays),
            }
        }
        AlarmRule::Interval {
            interval_minutes,
            next_fire_at_secs,
            message,
        } => {
            let message = message.trim().chars().take(100).collect::<String>();
            AlarmRule::Interval {
                interval_minutes: interval_minutes.clamp(1, MAX_ALARM_INTERVAL_MINUTES),
                next_fire_at_secs,
                message: if message.is_empty() {
                    DEFAULT_INTERVAL_MESSAGE.into()
                } else {
                    message
                },
            }
        }
    }
}

fn normalize_alarm_label(label: &str) -> String {
    let label = label.trim();
    if label.is_empty() {
        "闹钟".into()
    } else {
        label.into()
    }
}

fn normalize_weekdays(mut days: Vec<u8>) -> Vec<u8> {
    days.retain(|day| *day <= 6);
    days.sort_unstable();
    days.dedup();
    days
}

pub fn next_trigger_at<T: TimeZone>(alarm: &Alarm, now: DateTime<T>) -> Option<DateTime<T>> {
    if !alarm.enabled {
        return None;
    }
    match &alarm.rule {
        AlarmRule::Time {
            hour,
            minute,
            weekdays,
        } => {
            let target = NaiveTime::from_hms_opt(*hour as u32, *minute as u32, 0)?;
            for offset in 0..=7i64 {
                let date = now.date_naive() + ChronoDuration::days(offset);
                if !weekdays.is_empty()
                    && !weekdays.contains(&(date.weekday().num_days_from_sunday() as u8))
                {
                    continue;
                }
                let naive = date.and_time(target);
                let Some(at) = now.timezone().from_local_datetime(&naive).earliest() else {
                    continue;
                };
                if at >= now {
                    return Some(at);
                }
            }
            None
        }
        AlarmRule::Interval {
            next_fire_at_secs,
            ..
        } => now.timezone().timestamp_opt(*next_fire_at_secs, 0).single(),
    }
}

pub fn compute_next_alarm(alarms: &[Alarm], now: DateTime<Local>) -> Option<NextAlarm> {
    alarms
        .iter()
        .filter_map(|alarm| next_trigger_at(alarm, now).map(|at| (alarm.id.clone(), at.timestamp())))
        .min_by_key(|(_, at)| *at)
        .map(|(alarm_id, at_secs)| NextAlarm { alarm_id, at_secs })
}

pub fn alarm_due_key(alarm: &Alarm, now: DateTime<Local>) -> Option<String> {
    if !alarm.enabled {
        return None;
    }
    match &alarm.rule {
        AlarmRule::Time {
            hour,
            minute,
            weekdays,
        } if *hour as u32 == now.hour()
            && *minute as u32 == now.minute()
            && (weekdays.is_empty()
                || weekdays.contains(&(now.weekday().num_days_from_sunday() as u8))) =>
        {
            Some(format!("time|{}", now.format("%Y%m%d-%H%M")))
        }
        AlarmRule::Interval {
            next_fire_at_secs,
            ..
        } if *next_fire_at_secs <= now.timestamp() => {
            Some(format!("interval|{next_fire_at_secs}"))
        }
        _ => None,
    }
}

pub fn alarm_notification_content(alarm: &Alarm, now: DateTime<Local>) -> (String, String) {
    match &alarm.rule {
        AlarmRule::Interval { message, .. } => (
            alarm.label.clone(),
            message.replace("{time}", &now.format("%H:%M").to_string()),
        ),
        AlarmRule::Time { hour, minute, .. } => {
            let time = format!("{hour:02}:{minute:02}");
            let label = alarm.label.trim();
            let body = if label.is_empty() || label == "闹钟" {
                format!("{time} 的闹钟时间到了。")
            } else {
                format!("{label}（{time}）时间到了。")
            };
            ("闹钟提醒".into(), body)
        }
    }
}

pub fn format_remaining_cn(secs: i64) -> String {
    let s = secs.max(0);
    let d = s / 86400;
    let h = (s % 86400) / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if d > 0 {
        format!("{d}天 {h}小时")
    } else if h > 0 {
        format!("{h}小时 {m}分")
    } else if m > 0 {
        format!("{m}分 {sec}秒")
    } else {
        format!("{sec}秒")
    }
}
