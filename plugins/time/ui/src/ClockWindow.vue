<script setup lang="ts">
import Button from '@ui-sdk/Button.vue'
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { listen, type UnlistenFn } from '../../../ui-sdk/runtime'
import {
  CLOCK_STYLE_EVENTS,
  COUNTDOWN_THRESHOLD_SECS,
  DEFAULT_CLOCK_STYLE,
  FULL_WEEKDAY_LABELS,
  TIME_EVENTS,
  formatCountdown,
  getInitialTimeClockStyle,
  getTimeClockStyle,
  normalizeClockStyleClient,
  pad2,
  timePomoReset,
  timePomoSkip,
  timePomoToggle,
  timeSnapshot,
  type AlarmFiredPayload,
  type ClockStyle,
  type NextAlarm,
  type PomodoroSnapshot,
  type TimeSnapshot
} from './api'

const now = ref(new Date())
const alarms = ref<{ id: string; label: string }[]>([])
const next = ref<NextAlarm | null>(null)
const alarmFlashEnabled = ref(true)
const flashing = ref(false)
const initialStyle = getInitialTimeClockStyle()
const clickthrough = ref(Boolean(initialStyle?.pinned))
const style = ref<ClockStyle>(initialStyle ?? { ...DEFAULT_CLOCK_STYLE })
const pomo = ref<PomodoroSnapshot>({
  phase: 'work',
  remaining_secs: 25 * 60,
  total_secs: 25 * 60,
  running: false,
  rounds_today: 0
})
const pomoCapturedAtMs = ref(Date.now())

let ticker = 0
let syncTimer = 0
let flashTimer = 0
let disposed = false
let unlistenAlarm: UnlistenFn | null = null
let unlistenSnapshot: UnlistenFn | null = null
let unlistenClickthrough: UnlistenFn | null = null
let unlistenVisibility: UnlistenFn | null = null
let unlistenStyle: UnlistenFn | null = null
let pageVisible = !document.hidden

function applySnap(snap: TimeSnapshot) {
  alarms.value = snap.alarms
  next.value = snap.next
  alarmFlashEnabled.value = snap.alarm_clock_flash_enabled ?? true
  if (snap.pomodoro) {
    pomo.value = snap.pomodoro
    pomoCapturedAtMs.value = Date.now()
  }
}

async function refresh() {
  try {
    applySnap(await timeSnapshot())
  } catch {}
}

function flash() {
  flashing.value = true
  window.clearTimeout(flashTimer)
  flashTimer = window.setTimeout(() => {
    flashing.value = false
  }, 6000)
}

const miniTimeParts = computed(() => {
  const parts = [pad2(now.value.getHours()), pad2(now.value.getMinutes())]
  if (style.value.mini_time_format === 'hms') parts.push(pad2(now.value.getSeconds()))
  return parts
})
const miniTimeText = computed(() => miniTimeParts.value.join(':'))
const dateText = computed(
  () => `${now.value.getMonth() + 1}月${now.value.getDate()}日 · ${FULL_WEEKDAY_LABELS[now.value.getDay()] ?? ''}`
)

const nextAlarm = computed(() =>
  next.value ? alarms.value.find((a) => a.id === next.value?.alarm_id) : undefined
)
const remaining = computed(() => {
  if (!next.value) return null
  return Math.max(0, Math.round(next.value.at_secs - now.value.getTime() / 1000))
})
const imminent = computed(
  () => remaining.value !== null && remaining.value <= COUNTDOWN_THRESHOLD_SECS
)
const finalMinute = computed(
  () => alarmFlashEnabled.value && remaining.value !== null && remaining.value <= 60
)
const countdownText = computed(() =>
  remaining.value === null ? '' : formatCountdown(remaining.value)
)

const livePomoRemaining = computed(() => {
  if (!pomo.value.running) return pomo.value.remaining_secs
  const elapsed = Math.max(0, Math.floor((now.value.getTime() - pomoCapturedAtMs.value) / 1000))
  return Math.max(0, pomo.value.remaining_secs - elapsed)
})
const pomoPct = computed(() =>
  Math.round((1 - livePomoRemaining.value / Math.max(1, pomo.value.total_secs)) * 100)
)

const skin = computed(() => style.value.skin || 'mini')
const rootStyle = computed(() => {
  const s = style.value
  const clockColor = s.color === 'accent' ? 'var(--primary)' : s.color
  return {
    '--clock-color': clockColor,
    '--clock-font-weight': String(s.font_weight ?? 500),
    '--clock-content-opacity': String(s.content_opacity ?? 1),
    background:
      skin.value === 'mini'
        ? 'transparent'
        : `color-mix(in srgb, var(--bg) ${Math.round((s.background_opacity ?? 0.86) * 100)}%, transparent)`,
    border: skin.value === 'mini' ? 'none' : '1px solid color-mix(in srgb, var(--border) 70%, transparent)',
    boxShadow: skin.value === 'mini' ? 'none' : '0 8px 26px rgba(0, 0, 0, 0.32)',
    borderRadius: skin.value === 'mini' ? '0' : '15px'
  }
})

function stopClockTicker() {
  window.clearTimeout(ticker)
  ticker = 0
}

function startClockTicker() {
  stopClockTicker()
  if (!pageVisible) return
  now.value = new Date()
  const tick = () => {
    if (!pageVisible) return
    const current = new Date()
    const perSec =
      (skin.value === 'pomodoro' && pomo.value.running) ||
      style.value.mini_time_format === 'hms' ||
      imminent.value
    const delay = perSec
      ? 1000 - current.getMilliseconds()
      : 60_000 - (current.getSeconds() * 1000 + current.getMilliseconds())
    ticker = window.setTimeout(() => {
      now.value = new Date()
      tick()
    }, delay)
  }
  tick()
}

async function onPomoToggle() {
  try {
    applySnap(await timePomoToggle())
    startClockTicker()
  } catch {}
}

async function onPomoReset() {
  try {
    applySnap(await timePomoReset())
    startClockTicker()
  } catch {}
}

async function onPomoSkip() {
  try {
    applySnap(await timePomoSkip())
    startClockTicker()
  } catch {}
}

onMounted(async () => {
  void refresh()
  if (!initialStyle) {
    try {
      const loaded = await getTimeClockStyle()
      if (!disposed) {
        style.value = normalizeClockStyleClient(loaded)
        clickthrough.value = style.value.pinned
      }
    } catch {}
  }

  const s1 = await listen<ClockStyle>(CLOCK_STYLE_EVENTS.styleChanged, (e) => {
    style.value = normalizeClockStyleClient(e.payload)
    clickthrough.value = style.value.pinned
    if (pageVisible) startClockTicker()
  }).catch(() => null)
  if (disposed) { s1?.(); return }
  unlistenStyle = s1

  const s2 = await listen<boolean>(TIME_EVENTS.clickthrough, (e) => {
    clickthrough.value = Boolean(e.payload)
    style.value = { ...style.value, pinned: clickthrough.value }
  }).catch(() => null)
  if (disposed) { s2?.(); return }
  unlistenClickthrough = s2

  const s3 = await listen<TimeSnapshot>(TIME_EVENTS.snapshot, (e) => {
    applySnap(e.payload)
    if (pageVisible) startClockTicker()
  }).catch(() => null)
  if (disposed) { s3?.(); return }
  unlistenSnapshot = s3

  const s4 = await listen<boolean>(TIME_EVENTS.visibility, (e) => {
    pageVisible = Boolean(e.payload)
    if (pageVisible) {
      startClockTicker()
      if (!syncTimer) syncTimer = window.setInterval(refresh, 30_000)
      void refresh()
    } else {
      stopClockTicker()
      window.clearInterval(syncTimer)
      syncTimer = 0
    }
  }).catch(() => null)
  if (disposed) { s4?.(); return }
  unlistenVisibility = s4

  const s5 = await listen<AlarmFiredPayload>(TIME_EVENTS.alarm, (event) => {
    if (event.payload?.flash !== false) flash()
    void refresh()
  }).catch(() => null)
  if (disposed) { s5?.(); return }
  unlistenAlarm = s5

  if (pageVisible) {
    startClockTicker()
    syncTimer = window.setInterval(refresh, 30_000)
  }
})

onUnmounted(() => {
  disposed = true
  stopClockTicker()
  window.clearInterval(syncTimer)
  window.clearTimeout(flashTimer)
  unlistenStyle?.()
  unlistenAlarm?.()
  unlistenSnapshot?.()
  unlistenClickthrough?.()
  unlistenVisibility?.()
})
</script>

<template>
  <div
    class="clock-root"
    :data-tauri-drag-region="clickthrough ? undefined : ''"
    :class="[`skin-${skin}`, { flashing, imminent, locked: clickthrough }]"
    :style="rootStyle"
    @contextmenu.prevent
  >
    <div class="main" :data-tauri-drag-region="clickthrough ? undefined : ''">
      <template v-if="skin === 'pomodoro' && !imminent">
        <div class="pomo">
          <div class="pomo-phase">{{ pomo.phase === 'work' ? '专注中' : '休息中' }} · 今日 {{ pomo.rounds_today }} 轮</div>
          <div class="pomo-time" :style="{ fontSize: `${42 * style.scale}px` }">{{ formatCountdown(livePomoRemaining) }}</div>
          <div class="pomo-bar"><div class="pomo-fill" :style="{ width: `${pomoPct}%` }" /></div>
          <div class="pomo-btns">
            <Button variant="outline" size="sm" class="pomo-btn" @click.stop="onPomoToggle">{{ pomo.running ? '暂停' : '开始' }}</Button>
            <Button variant="outline" size="sm" class="pomo-btn" @click.stop="onPomoReset">重置</Button>
            <Button variant="outline" size="sm" class="pomo-btn" @click.stop="onPomoSkip">跳过</Button>
          </div>
        </div>
      </template>

      <template v-else-if="skin === 'card'">
        <div class="card-time" :style="{ fontSize: `${40 * style.scale}px` }">{{ miniTimeText }}</div>
        <div class="card-date">{{ imminent ? `${nextAlarm?.label || '闹钟'} ${countdownText}` : dateText }}</div>
      </template>

      <template v-else-if="skin === 'mini'">
        <div
          class="mini-display"
          :style="{ fontSize: `${(style.mini_layout === 'vertical' ? 38 : 46) * style.scale}px` }"
        >
          <div class="mini-time" :class="{ 'alarm-pulse': finalMinute }">
            <div v-if="style.mini_layout === 'vertical'" class="mini-vertical">
              <span>{{ miniTimeParts[0] }}</span>
              <span class="separator">:</span>
              <span>{{ miniTimeParts[1] }}</span>
              <template v-if="style.mini_time_format === 'hms'">
                <span class="separator">:</span>
                <span>{{ miniTimeParts[2] }}</span>
              </template>
            </div>
            <div v-else class="time">{{ miniTimeText }}</div>
          </div>
          <div v-if="imminent" class="alarm-status">{{ countdownText }}</div>
        </div>
      </template>

      <template v-else>
        <div class="countdown" :style="{ fontSize: `${52 * style.scale}px` }">{{ countdownText }}</div>
        <div class="date warn">{{ nextAlarm?.label || '闹钟' }} 即将响起</div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.clock-root {
  position: relative;
  box-sizing: border-box;
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
  overflow: hidden;
  user-select: none;
}
.main {
  display: flex;
  flex-direction: column;
  align-items: center;
  width: 100%;
  opacity: var(--clock-content-opacity, 1);
  font-family: 'Segoe UI Variable Display', 'Segoe UI', sans-serif;
  font-variant-numeric: tabular-nums;
}
.time, .card-time, .pomo-time, .countdown, .mini-vertical {
  font-weight: var(--clock-font-weight, 500);
  color: var(--clock-color, var(--text));
  line-height: 1.05;
}
.skin-mini .time, .skin-mini .mini-vertical {
  text-shadow: 0 2px 10px rgb(0 0 0 / 50%);
}
.mini-vertical { display: flex; flex-direction: column; align-items: center; line-height: 0.94; }
.mini-vertical .separator { font-size: 0.48em; opacity: 0.65; }
.card-date { margin-top: 4px; font-size: 12px; color: var(--text-muted); }
.alarm-status { font-size: 0.34em; color: #f59e0b; font-weight: 600; }
.pomo { display: flex; flex-direction: column; align-items: center; gap: 5px; width: 100%; }
.pomo-phase { font-size: 11.5px; color: var(--text-muted); }
.pomo-bar { width: 80%; height: 5px; border-radius: 999px; background: rgb(148 163 184 / 24%); overflow: hidden; }
.pomo-fill { height: 100%; border-radius: 999px; background: var(--clock-color, var(--primary)); transition: width 0.35s linear; }
.pomo-btns { display: flex; gap: 6px; margin-top: 2px; }
.pomo-btn { font-size: 11px; padding: 2px 10px; -webkit-app-region: no-drag; }
.clock-root.locked, .clock-root.locked * { -webkit-app-region: no-drag !important; pointer-events: none; }
:global(html), :global(body), :global(#app) {
  width: 100%; height: 100%; margin: 0; overflow: hidden; background: transparent !important;
}
</style>
