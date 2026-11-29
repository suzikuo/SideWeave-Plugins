<script setup lang="ts">
import { computed } from 'vue'
import Icon from '../../../../ui-sdk/Icon.vue'
import {
  COUNTDOWN_THRESHOLD_SECS,
  FULL_WEEKDAY_LABELS,
  formatAlarmTime,
  formatCountdown,
  formatRemaining,
  pad2,
  type Alarm,
  type ClockStyle,
  type NextAlarm,
  type PomodoroSnapshot
} from '../api'

const props = defineProps<{
  now: Date
  alarms: Alarm[]
  next: NextAlarm | null
  clockStyle: ClockStyle
  pomodoro: PomodoroSnapshot
  firedLabel: string
}>()

const emit = defineEmits<{
  (e: 'toggle-clock'): void
  (e: 'toggle-pinned'): void
  (e: 'open-focus'): void
}>()

const hmText = computed(() => `${pad2(props.now.getHours())}:${pad2(props.now.getMinutes())}`)
const secText = computed(() => pad2(props.now.getSeconds()))
const dateText = computed(() => {
  const y = props.now.getFullYear()
  const m = props.now.getMonth() + 1
  const d = props.now.getDate()
  const wd = FULL_WEEKDAY_LABELS[props.now.getDay()] ?? ''
  return `${y}年${m}月${d}日 · ${wd}`
})

const nextAlarm = computed(() =>
  props.next ? props.alarms.find((a) => a.id === props.next?.alarm_id) : undefined
)
const nextAlarmTimeLabel = computed(() => {
  const a = nextAlarm.value
  if (!a) return '--:--'
  if (a.rule.type === 'time') return formatAlarmTime(a.rule)
  const at = new Date(a.rule.next_fire_at_secs * 1000)
  return formatAlarmTime({ hour: at.getHours(), minute: at.getMinutes() })
})

const remaining = computed(() => {
  if (!props.next) return null
  return Math.max(0, Math.round(props.next.at_secs - props.now.getTime() / 1000))
})
const imminent = computed(
  () => remaining.value !== null && remaining.value <= COUNTDOWN_THRESHOLD_SECS
)
const countdownText = computed(() =>
  remaining.value === null ? '' : formatCountdown(remaining.value)
)
const upcomingText = computed(() =>
  remaining.value === null ? '' : formatRemaining(remaining.value)
)

const isClockVisible = computed(() => Boolean(props.clockStyle.clock_visible))
const isPinned = computed(() => Boolean(props.clockStyle.pinned))
</script>

<template>
  <section class="hero" :class="{ imminent }">
    <div v-if="firedLabel" class="alarm-banner" role="alert">
      <Icon name="bell" :size="15" />
      <span>闹钟：{{ firedLabel }} —— 时间到了！</span>
    </div>

    <div class="hero-main">
      <div class="clock-readout">
        <div class="digits" aria-live="off">
          <span class="hm">{{ hmText }}</span>
          <span class="sec">:{{ secText }}</span>
        </div>
        <div class="meta-row">
          <span class="date-label">{{ dateText }}</span>
          <button
            v-if="pomodoro.running"
            type="button"
            class="status-pill focus-pill"
            @click="emit('open-focus')"
          >
            <span class="pulse-dot" />
            {{ pomodoro.phase === 'work' ? '专注中' : '休息中' }}
            {{ formatCountdown(pomodoro.remaining_secs) }}
          </button>
        </div>
      </div>

      <div class="hero-controls">
        <button
          type="button"
          class="ctrl-pill"
          :class="{ active: isClockVisible }"
          :title="isClockVisible ? '隐藏桌面悬浮钟' : '在桌面显示悬浮钟'"
          @click="emit('toggle-clock')"
        >
          <span class="dot" :class="{ on: isClockVisible }" />
          <Icon name="clock" :size="14" />
          <span>{{ isClockVisible ? '悬浮钟已开' : '打开悬浮钟' }}</span>
        </button>

        <button
          type="button"
          class="ctrl-pill"
          :class="{ pinned: isPinned }"
          :disabled="!isClockVisible"
          :title="
            !isClockVisible
              ? '请先打开悬浮钟'
              : isPinned
                ? '悬浮钟当前完全穿透鼠标，点击恢复可拖动与右键菜单'
                : '固定位置并启用原生鼠标穿透（不影响下方窗口点击）'
          "
          @click="emit('toggle-pinned')"
        >
          <Icon name="pin" :size="14" />
          <span>{{ isPinned ? '穿透固定中 · 取消' : '固定穿透' }}</span>
        </button>
      </div>
    </div>

    <div class="hero-footer">
      <template v-if="next && imminent">
        <div class="imminent-bar">
          <span class="countdown-big">{{ countdownText }}</span>
          <span class="imminent-label">{{ nextAlarm?.label || '闹钟' }} 即将响起</span>
        </div>
      </template>
      <template v-else-if="next">
        <div class="next-info">
          <Icon name="bell" :size="13" />
          <span>下个闹钟 <strong>{{ nextAlarmTimeLabel }}</strong>（{{ nextAlarm?.label || '闹钟' }}）· 还有 {{ upcomingText }}</span>
        </div>
      </template>
      <template v-else>
        <div class="next-info muted">
          <Icon name="bell" :size="13" />
          <span>暂无启用中的闹钟 · 今日已完成 {{ pomodoro.rounds_today }} 轮番茄</span>
        </div>
      </template>
    </div>
  </section>
</template>

<style scoped>
.hero {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 18px 20px 14px;
  border-radius: 14px;
  border: 1px solid var(--border);
  background: linear-gradient(
    135deg,
    color-mix(in srgb, var(--primary) 8%, var(--surface-subtle)),
    color-mix(in srgb, var(--surface-subtle) 85%, transparent)
  );
}
.hero.imminent {
  border-color: color-mix(in srgb, var(--warning, #f59e0b) 55%, var(--border));
  background: linear-gradient(
    135deg,
    color-mix(in srgb, var(--warning, #f59e0b) 14%, var(--surface-subtle)),
    color-mix(in srgb, var(--surface-subtle) 85%, transparent)
  );
}
.alarm-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-radius: 10px;
  border: 1px solid color-mix(in srgb, var(--primary) 50%, transparent);
  background: color-mix(in srgb, var(--primary) 16%, transparent);
  color: var(--text);
  font-size: 12.5px;
  font-weight: 550;
}
.hero-main {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
}
.clock-readout {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.digits {
  display: flex;
  align-items: baseline;
  font-family: 'Segoe UI Variable Display', 'Segoe UI', system-ui, sans-serif;
  font-variant-numeric: tabular-nums;
  line-height: 1;
  letter-spacing: -0.02em;
}
.hm {
  font-size: 42px;
  font-weight: 700;
  color: var(--text);
}
.sec {
  font-size: 22px;
  font-weight: 500;
  color: var(--text-muted);
  margin-left: 2px;
}
.meta-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.date-label {
  font-size: 12.5px;
  color: var(--text-muted);
}
.status-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 2px 9px;
  border-radius: 999px;
  border: 1px solid color-mix(in srgb, var(--primary) 35%, var(--border));
  background: color-mix(in srgb, var(--primary) 12%, transparent);
  color: var(--primary);
  font-size: 11.5px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  cursor: pointer;
}
.pulse-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--primary);
  animation: pulse 1.2s ease-in-out infinite;
}
@keyframes pulse {
  0%, 100% { opacity: 1; transform: scale(1); }
  50% { opacity: 0.45; transform: scale(0.82); }
}
.hero-controls {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.ctrl-pill {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-height: 34px;
  padding: 0 13px;
  border-radius: 10px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12.5px;
  font-weight: 550;
  cursor: pointer;
  transition: border-color 0.15s, background-color 0.15s, color 0.15s;
}
.ctrl-pill:hover:not(:disabled) {
  border-color: var(--border-strong);
  background: var(--surface-container);
}
.ctrl-pill:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
.ctrl-pill.active {
  border-color: color-mix(in srgb, var(--primary) 45%, var(--border));
  background: color-mix(in srgb, var(--primary) 12%, var(--surface));
  color: var(--primary);
}
.ctrl-pill.pinned {
  border-color: color-mix(in srgb, var(--warning, #f59e0b) 55%, var(--border));
  background: color-mix(in srgb, var(--warning, #f59e0b) 15%, var(--surface));
  color: var(--warning, #f59e0b);
}
.dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--text-muted);
  opacity: 0.5;
}
.dot.on {
  background: #22c55e;
  opacity: 1;
  box-shadow: 0 0 6px rgb(34 197 94 / 65%);
}
.hero-footer {
  padding-top: 10px;
  border-top: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
}
.next-info {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
  color: var(--text-muted);
}
.next-info strong {
  color: var(--text);
  font-variant-numeric: tabular-nums;
}
.next-info.muted {
  opacity: 0.85;
}
.imminent-bar {
  display: flex;
  align-items: baseline;
  gap: 10px;
}
.countdown-big {
  font-size: 24px;
  font-weight: 750;
  font-variant-numeric: tabular-nums;
  color: var(--warning, #f59e0b);
}
.imminent-label {
  font-size: 12.5px;
  color: var(--text);
  font-weight: 550;
}
</style>
