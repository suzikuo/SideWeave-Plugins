<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { onPluginLifecycle, pluginOnEvent } from '../../../ui-sdk/runtime'
import Icon from '../../../ui-sdk/Icon.vue'
import Toast from '../../../ui-sdk/Toast.vue'
import AlarmsTab from './components/AlarmsTab.vue'
import ClockHero from './components/ClockHero.vue'
import ClockStyleTab from './components/ClockStyleTab.vue'
import FocusTab from './components/FocusTab.vue'
import NotificationTab from './components/NotificationTab.vue'
import {
  DEFAULT_CLOCK_STYLE,
  normalizeClockStyleClient,
  saveTimeClockStyle,
  timeResetClockPosition,
  timeSetPinned,
  timeSnapshot,
  timeToggleClock,
  type Alarm,
  type ClockStyle,
  type CountdownTimer,
  type NextAlarm,
  type NotificationMethod,
  type PomodoroSnapshot,
  type TimeSnapshot
} from './api'

type TabId = 'alarms' | 'focus' | 'style' | 'notify'
const activeTab = ref<TabId>('alarms')

const now = ref(new Date())
const alarms = ref<Alarm[]>([])
const next = ref<NextAlarm | null>(null)
const notificationMethod = ref<NotificationMethod>('sidebar')
const notificationDurationSecs = ref(12)
const alarmClockFlashEnabled = ref(true)
const clockStyle = ref<ClockStyle>({ ...DEFAULT_CLOCK_STYLE })
const pomodoro = ref<PomodoroSnapshot>({
  phase: 'work',
  remaining_secs: 25 * 60,
  total_secs: 25 * 60,
  running: false,
  rounds_today: 0
})
const pomoCapturedAtMs = ref(Date.now())
const timers = ref<CountdownTimer[]>([])

const firedLabel = ref('')
const toast = ref('')
const toastKind = ref<'info' | 'error' | 'success'>('info')

let ticker = 0
let syncTimer = 0
let flashTimer = 0
let disposed = false
let pluginActive = false
let pendingAlarmLabel: string | null = null
let unlistenEvents: Array<() => void> = []
let unlistenLifecycle: (() => void) | null = null
let styleRevision = 0
let styleSaveQueue: Promise<void> = Promise.resolve()

const enabledAlarmsCount = computed(() => alarms.value.filter((a) => a.enabled).length)
const focusRunning = computed(
  () => pomodoro.value.running || timers.value.some((t) => t.running)
)

function showToast(message: string, kind: 'info' | 'error' | 'success' = 'info') {
  toastKind.value = kind
  toast.value = ''
  requestAnimationFrame(() => {
    toast.value = message
  })
}

function flashAlarm(label: string) {
  firedLabel.value = label || '闹钟'
  window.clearTimeout(flashTimer)
  flashTimer = window.setTimeout(() => {
    firedLabel.value = ''
  }, 8000)
}

function applySnapshot(snap: TimeSnapshot) {
  alarms.value = snap.alarms
  next.value = snap.next
  notificationMethod.value = snap.notification_method ?? 'sidebar'
  notificationDurationSecs.value = snap.notification_duration_secs ?? 12
  alarmClockFlashEnabled.value = snap.alarm_clock_flash_enabled ?? true
  if (snap.clock_style) {
    clockStyle.value = normalizeClockStyleClient(snap.clock_style)
  }
  if (snap.pomodoro) {
    pomodoro.value = snap.pomodoro
    pomoCapturedAtMs.value = Date.now()
  }
  if (Array.isArray(snap.timers)) {
    timers.value = snap.timers
  }
}

async function refresh() {
  try {
    applySnapshot(await timeSnapshot())
  } catch (e) {
    showToast(String(e), 'error')
  }
}

async function onToggleClock() {
  try {
    const snap = await timeToggleClock()
    applySnapshot(snap)
  } catch (e) {
    showToast(String(e), 'error')
  }
}

async function onTogglePinned() {
  const nextPinned = !clockStyle.value.pinned
  try {
    const snap = await timeSetPinned(nextPinned)
    applySnapshot(snap)
    showToast(
      nextPinned
        ? '悬浮钟已固定并完全穿透鼠标（可从本页或侧边栏预览恢复）'
        : '已取消固定，悬浮钟恢复拖动与右键菜单',
      'success'
    )
  } catch (e) {
    showToast(String(e), 'error')
  }
}

async function onResetPosition() {
  try {
    const snap = await timeResetClockPosition()
    applySnapshot(snap)
    showToast('已重置悬浮钟位置', 'success')
  } catch (e) {
    showToast(String(e), 'error')
  }
}

async function onUpdateStyle(patch: Partial<ClockStyle>) {
  const nextStyle = normalizeClockStyleClient({ ...clockStyle.value, ...patch })
  const rev = ++styleRevision
  clockStyle.value = nextStyle
  const saveTask = styleSaveQueue.then(async () => {
    const snap = await saveTimeClockStyle(nextStyle)
    if (rev === styleRevision) {
      applySnapshot(snap)
    }
  })
  styleSaveQueue = saveTask.catch(() => {})
  try {
    await saveTask
  } catch (e) {
    showToast(String(e), 'error')
  }
}

function setPluginActive(active: boolean) {
  pluginActive = active
  window.clearInterval(ticker)
  window.clearInterval(syncTimer)
  ticker = 0
  syncTimer = 0
  if (!active) return

  now.value = new Date()
  void refresh()
  ticker = window.setInterval(() => {
    now.value = new Date()
  }, 1000)
  syncTimer = window.setInterval(refresh, 60_000)
  if (pendingAlarmLabel) {
    flashAlarm(pendingAlarmLabel)
    pendingAlarmLabel = null
  }
}

function onContextMenu(event: MouseEvent) {
  const target = event.target as HTMLElement | null
  if (
    target &&
    (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)
  ) {
    return
  }
  event.preventDefault()
}

onMounted(async () => {
  unlistenLifecycle = onPluginLifecycle(setPluginActive)
  try {
    const stops = await Promise.all([
      pluginOnEvent<TimeSnapshot>('time.state', (snap) => {
        if (pluginActive && snap) applySnapshot(snap)
      }),
      pluginOnEvent<Partial<ClockStyle>>('time.clock_style', (style) => {
        if (pluginActive && style) {
          clockStyle.value = normalizeClockStyleClient(style)
        }
      }),
      pluginOnEvent<{ label?: string }>('time.alarm', (payload) => {
        const label = payload?.label ?? '闹钟'
        if (pluginActive) {
          flashAlarm(label)
          void refresh()
        } else {
          pendingAlarmLabel = label
        }
      })
    ])
    if (disposed) {
      for (const stop of stops) stop()
      return
    }
    unlistenEvents = stops
  } catch {
    // Low-frequency refresh handles environments without event capability
  }
})

onUnmounted(() => {
  disposed = true
  window.clearInterval(ticker)
  window.clearInterval(syncTimer)
  window.clearTimeout(flashTimer)
  for (const stop of unlistenEvents) stop()
  unlistenEvents = []
  unlistenLifecycle?.()
  unlistenLifecycle = null
})
</script>

<template>
  <div class="time-view" @contextmenu="onContextMenu">
    <ClockHero
      :now="now"
      :alarms="alarms"
      :next="next"
      :clock-style="clockStyle"
      :pomodoro="pomodoro"
      :fired-label="firedLabel"
      @toggle-clock="onToggleClock"
      @toggle-pinned="onTogglePinned"
      @open-focus="activeTab = 'focus'"
    />

    <nav class="tab-bar" role="tablist" aria-label="时钟功能分区">
      <button
        type="button"
        role="tab"
        class="tab-btn"
        :class="{ active: activeTab === 'alarms' }"
        :aria-selected="activeTab === 'alarms'"
        @click="activeTab = 'alarms'"
      >
        <Icon name="bell" :size="14" />
        <span>闹钟提醒</span>
        <span v-if="enabledAlarmsCount > 0" class="tab-badge">{{ enabledAlarmsCount }}</span>
      </button>

      <button
        type="button"
        role="tab"
        class="tab-btn"
        :class="{ active: activeTab === 'focus' }"
        :aria-selected="activeTab === 'focus'"
        @click="activeTab = 'focus'"
      >
        <Icon name="clock" :size="14" />
        <span>番茄与倒计时</span>
        <span v-if="focusRunning" class="live-dot" />
      </button>

      <button
        type="button"
        role="tab"
        class="tab-btn"
        :class="{ active: activeTab === 'style' }"
        :aria-selected="activeTab === 'style'"
        @click="activeTab = 'style'"
      >
        <Icon name="palette" :size="14" />
        <span>悬浮钟外观</span>
      </button>

      <button
        type="button"
        role="tab"
        class="tab-btn"
        :class="{ active: activeTab === 'notify' }"
        :aria-selected="activeTab === 'notify'"
        @click="activeTab = 'notify'"
      >
        <Icon name="settings" :size="14" />
        <span>通知设置</span>
      </button>
    </nav>

    <main class="tab-content">
      <AlarmsTab
        v-if="activeTab === 'alarms'"
        :alarms="alarms"
        :now="now"
        @refresh="refresh"
        @toast="showToast"
      />
      <FocusTab
        v-else-if="activeTab === 'focus'"
        :pomodoro="pomodoro"
        :pomo-captured-at-ms="pomoCapturedAtMs"
        :timers="timers"
        :clock-style="clockStyle"
        :now="now"
        @snapshot="applySnapshot"
        @update-style="onUpdateStyle"
        @toast="showToast"
      />
      <ClockStyleTab
        v-else-if="activeTab === 'style'"
        :clock-style="clockStyle"
        :pomodoro="pomodoro"
        :now="now"
        @update-style="onUpdateStyle"
        @reset-position="onResetPosition"
      />
      <NotificationTab
        v-else
        v-model:notification-method="notificationMethod"
        v-model:notification-duration-secs="notificationDurationSecs"
        v-model:alarm-clock-flash-enabled="alarmClockFlashEnabled"
        @toast="showToast"
      />
    </main>

    <Toast :message="toast" :kind="toastKind" @done="toast = ''" />
  </div>
</template>

<style scoped>
.time-view {
  display: flex;
  flex-direction: column;
  min-height: 100%;
  gap: 14px;
  padding-bottom: 16px;
}
.tab-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 4px;
  border-radius: 11px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
}
.tab-btn {
  flex: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  min-height: 34px;
  padding: 0 10px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--text-muted);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  transition: background-color 0.15s, color 0.15s, box-shadow 0.15s;
}
.tab-btn:hover {
  color: var(--text);
}
.tab-btn.active {
  background: var(--surface);
  color: var(--text);
  font-weight: 600;
  box-shadow: 0 1px 3px rgb(0 0 0 / 12%);
}
.tab-badge {
  padding: 0 6px;
  min-width: 18px;
  height: 18px;
  line-height: 18px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--primary);
  font-size: 11px;
  font-weight: 650;
}
.live-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #22c55e;
  box-shadow: 0 0 6px rgb(34 197 94 / 70%);
}
.tab-content {
  flex: 1;
  min-height: 0;
}
</style>
