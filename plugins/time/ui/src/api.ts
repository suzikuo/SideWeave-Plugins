import { pluginCall } from '../../../ui-sdk/runtime'

export type AlarmRule =
  | { type: 'time'; hour: number; minute: number; weekdays: number[] }
  | { type: 'interval'; interval_minutes: number; next_fire_at_secs: number; message: string }

export interface Alarm {
  id: string
  label: string
  rule: AlarmRule
  enabled: boolean
}

export interface AlarmInput {
  label: string
  rule: AlarmRule
  enabled: boolean
}

export interface NextAlarm {
  alarm_id: string
  at_secs: number
}

export type NotificationMethod = 'native' | 'desktop' | 'sidebar'

export interface ClockStyle {
  background_opacity: number
  content_opacity: number
  scale: number
  color: string // "accent" | "#RRGGBB"
  pos_x?: number | null
  pos_y?: number | null
  clock_visible?: boolean
  skin: 'mini' | 'card' | 'pomodoro'
  mini_time_format: 'hm' | 'hms'
  mini_layout: 'horizontal' | 'vertical'
  font_weight: 400 | 500 | 700
  pomo_work_min: number
  pomo_break_min: number
  pinned: boolean
  theme_mode: 'auto' | 'dark' | 'light'
}

export interface PomodoroSnapshot {
  phase: 'work' | 'break'
  remaining_secs: number
  total_secs: number
  running: boolean
  rounds_today: number
}

export interface CountdownTimer {
  id: string
  label: string
  total_secs: number
  remaining_secs: number
  running: boolean
  target_end_unix?: number | null
}

export interface TimeSnapshot {
  now_local: string
  hour: number
  minute: number
  second: number
  weekday: number
  alarms: Alarm[]
  next: NextAlarm | null
  notification_method: NotificationMethod
  notification_duration_secs: number
  alarm_clock_flash_enabled: boolean
  clock_style: ClockStyle
  pomodoro: PomodoroSnapshot
  timers: CountdownTimer[]
}

export const DEFAULT_CLOCK_STYLE: ClockStyle = {
  background_opacity: 0.86,
  content_opacity: 1,
  scale: 1,
  color: 'accent',
  clock_visible: false,
  skin: 'mini',
  mini_time_format: 'hm',
  mini_layout: 'horizontal',
  font_weight: 500,
  pomo_work_min: 25,
  pomo_break_min: 5,
  pinned: false,
  theme_mode: 'auto'
}

// ---------- Commands ----------

export const timeListAlarms = () => pluginCall<Alarm[]>('list_alarms')
export const timeAddAlarm = (alarm: AlarmInput) => pluginCall<Alarm>('add_alarm', { alarm })
export const timeUpdateAlarm = (id: string, alarm: AlarmInput) =>
  pluginCall<Alarm>('update_alarm', { id, alarm })
export const timeRemoveAlarm = (id: string) => pluginCall<void>('remove_alarm', { id })
export const timeSnapshot = () => pluginCall<TimeSnapshot>('snapshot')

export const timeSaveNotificationMethod = (method: NotificationMethod) =>
  pluginCall<NotificationMethod>('save_notification_method', { method })
export const timeSaveNotificationDuration = (duration_secs: number) =>
  pluginCall<number>('save_notification_duration', { duration_secs })
export const timeSetAlarmClockFlash = (enabled: boolean) =>
  pluginCall<boolean>('set_alarm_clock_flash', { enabled })
export const timeTestNotify = () => pluginCall<void>('test_notify')

export const timeToggleClock = () => pluginCall<TimeSnapshot>('toggle_clock')
export const timeSetPinned = (pinned: boolean) =>
  pluginCall<TimeSnapshot>('set_pinned', { enabled: pinned })
export const timeResetClockPosition = () => pluginCall<TimeSnapshot>('reset_clock_position')

export const getTimeClockStyle = () => pluginCall<ClockStyle>('get_clock_style')
export const saveTimeClockStyle = (style: ClockStyle) =>
  pluginCall<TimeSnapshot>('save_clock_style', { style })

export const timePomoToggle = () => pluginCall<TimeSnapshot>('pomo_toggle')
export const timePomoReset = () => pluginCall<TimeSnapshot>('pomo_reset')
export const timePomoSkip = () => pluginCall<TimeSnapshot>('pomo_skip')

export const timeTimerStart = (params: { id?: string; label?: string; total_secs?: number }) =>
  pluginCall<TimeSnapshot>('timer_start', params)
export const timeTimerReset = (id: string) => pluginCall<TimeSnapshot>('timer_reset', { id })
export const timeTimerRemove = (id: string) => pluginCall<TimeSnapshot>('timer_remove', { id })

export const timeNotify = (title: string, body: string) =>
  pluginCall<void>('notify', { title, body })

// ---------- Events ----------

export const TIME_EVENTS = {
  alarm: 'time://alarm',
  snapshot: 'time://clock-snapshot',
  visibility: 'time://clock-visibility',
  clickthrough: 'time://clickthrough'
} as const

export const CLOCK_STYLE_EVENTS = { styleChanged: 'time://clock-style' } as const

export interface AlarmFiredPayload {
  id: string
  label: string
  flash?: boolean
}

// ---------- Helpers ----------

export const COUNTDOWN_THRESHOLD_SECS = 5 * 60
export const WEEKDAY_LABELS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六']
export const FULL_WEEKDAY_LABELS = ['星期日', '星期一', '星期二', '星期三', '星期四', '星期五', '星期六']
export const WEEKDAY_CHIP_ORDER = [1, 2, 3, 4, 5, 6, 0]

export function formatWeekdays(days: number[]): string {
  if (!days.length) return '仅一次'
  if (days.length === 7) return '每天'
  const sorted = [...days].sort((a, b) => a - b)
  if (sorted.join(',') === '1,2,3,4,5') return '工作日'
  if (sorted.join(',') === '0,6') return '周末'
  return sorted.map((d) => WEEKDAY_LABELS[d] ?? '').join(' ')
}

export function pad2(n: number): string {
  return String(Math.max(0, Math.floor(n))).padStart(2, '0')
}

export function formatAlarmTime(a: { hour: number; minute: number }): string {
  return `${pad2(a.hour)}:${pad2(a.minute)}`
}

export function formatRemaining(secs: number): string {
  const s = Math.max(0, Math.floor(secs))
  const d = Math.floor(s / 86400)
  const h = Math.floor((s % 86400) / 3600)
  const m = Math.floor((s % 3600) / 60)
  const sec = s % 60
  if (d > 0) return `${d}天 ${h}小时`
  if (h > 0) return `${h}小时 ${m}分`
  if (m > 0) return `${m}分 ${sec}秒`
  return `${sec}秒`
}

export function formatCountdown(secs: number): string {
  const s = Math.max(0, Math.floor(secs))
  const h = Math.floor(s / 3600)
  const m = Math.floor((s % 3600) / 60)
  const sec = s % 60
  return h > 0 ? `${pad2(h)}:${pad2(m)}:${pad2(sec)}` : `${pad2(m)}:${pad2(sec)}`
}

export function normalizeClockStyleClient(value: Partial<ClockStyle> | null | undefined): ClockStyle {
  if (!value) return { ...DEFAULT_CLOCK_STYLE }
  const fontWeight = value.font_weight
  return {
    ...DEFAULT_CLOCK_STYLE,
    ...value,
    background_opacity:
      typeof value.background_opacity === 'number' && Number.isFinite(value.background_opacity)
        ? value.background_opacity
        : DEFAULT_CLOCK_STYLE.background_opacity,
    content_opacity:
      typeof value.content_opacity === 'number' && Number.isFinite(value.content_opacity)
        ? value.content_opacity
        : DEFAULT_CLOCK_STYLE.content_opacity,
    scale:
      typeof value.scale === 'number' && Number.isFinite(value.scale)
        ? value.scale
        : DEFAULT_CLOCK_STYLE.scale,
    color: typeof value.color === 'string' && value.color ? value.color : 'accent',
    skin: value.skin === 'pomodoro' ? 'pomodoro' : value.skin === 'card' ? 'card' : 'mini',
    mini_time_format: value.mini_time_format === 'hms' ? 'hms' : 'hm',
    mini_layout: value.mini_layout === 'vertical' ? 'vertical' : 'horizontal',
    font_weight: fontWeight === 400 ? 400 : fontWeight === 700 ? 700 : 500,
    theme_mode: value.theme_mode === 'dark' ? 'dark' : value.theme_mode === 'light' ? 'light' : 'auto',
    pinned: Boolean(value.pinned),
    clock_visible: Boolean(value.clock_visible)
  }
}

export function getInitialTimeClockStyle(): ClockStyle | null {
  try {
    const encoded = new URLSearchParams(window.location.search).get('style')
    if (!encoded) return null
    const parsed = JSON.parse(encoded)
    if (!parsed || typeof parsed !== 'object') return null
    return normalizeClockStyleClient(parsed as Partial<ClockStyle>)
  } catch {
    return null
  }
}
