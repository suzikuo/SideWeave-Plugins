<script setup lang="ts">
import { computed, ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '../../../../ui-sdk/Icon.vue'
import {
  formatCountdown,
  timePomoReset,
  timePomoSkip,
  timePomoToggle,
  timeTimerRemove,
  timeTimerReset,
  timeTimerStart,
  type ClockStyle,
  type CountdownTimer,
  type PomodoroSnapshot,
  type TimeSnapshot
} from '../api'

const props = defineProps<{
  pomodoro: PomodoroSnapshot
  pomoCapturedAtMs: number
  timers: CountdownTimer[]
  clockStyle: ClockStyle
  now: Date
}>()

const emit = defineEmits<{
  (e: 'snapshot', snap: TimeSnapshot): void
  (e: 'update-style', patch: Partial<ClockStyle>): void
  (e: 'toast', message: string, kind: 'info' | 'error' | 'success'): void
}>()

const customMinutes = ref(10)
const customLabel = ref('')

const livePomoRemaining = computed(() => {
  if (!props.pomodoro.running) return props.pomodoro.remaining_secs
  const elapsed = Math.max(0, Math.floor((props.now.getTime() - props.pomoCapturedAtMs) / 1000))
  return Math.max(0, props.pomodoro.remaining_secs - elapsed)
})

const pomoProgress = computed(() => {
  const total = Math.max(1, props.pomodoro.total_secs)
  return Math.min(1, Math.max(0, 1 - livePomoRemaining.value / total))
})

const RING_RADIUS = 58
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS
const ringDashOffset = computed(() => RING_CIRCUMFERENCE * (1 - pomoProgress.value))

function liveTimerRemaining(t: CountdownTimer): number {
  if (!t.running) return t.remaining_secs
  if (t.target_end_unix) {
    return Math.max(0, Math.round(t.target_end_unix - props.now.getTime() / 1000))
  }
  const elapsed = Math.max(0, Math.floor((props.now.getTime() - props.pomoCapturedAtMs) / 1000))
  return Math.max(0, t.remaining_secs - elapsed)
}

function clampNum(v: string, min: number, max: number, fallback: number): number {
  const n = Math.floor(Number(v))
  if (!Number.isFinite(n)) return fallback
  return Math.min(max, Math.max(min, n))
}

async function onPomoToggle() {
  try {
    emit('snapshot', await timePomoToggle())
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function onPomoReset() {
  try {
    emit('snapshot', await timePomoReset())
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function onPomoSkip() {
  try {
    emit('snapshot', await timePomoSkip())
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function startQuickTimer(minutes: number, label = '') {
  try {
    const snap = await timeTimerStart({
      total_secs: Math.max(1, Math.min(1440, Math.floor(minutes))) * 60,
      label: label.trim()
    })
    emit('snapshot', snap)
    emit('toast', `已启动 ${minutes} 分钟倒计时`, 'success')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function startCustomTimer() {
  const mins = clampNum(String(customMinutes.value), 1, 1440, 10)
  await startQuickTimer(mins, customLabel.value)
  customLabel.value = ''
}

async function toggleTimer(id: string) {
  try {
    emit('snapshot', await timeTimerStart({ id }))
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function resetTimer(id: string) {
  try {
    emit('snapshot', await timeTimerReset(id))
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function removeTimer(id: string) {
  try {
    emit('snapshot', await timeTimerRemove(id))
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}
</script>

<template>
  <div class="focus-tab">
    <!-- Synchronized Pomodoro -->
    <section class="panel pomo-panel">
      <div class="panel-head">
        <h3>番茄专注钟</h3>
        <span class="rounds-badge">今日已完成 {{ pomodoro.rounds_today }} 轮</span>
      </div>

      <div class="pomo-body">
        <div class="ring-wrap" :class="{ break: pomodoro.phase === 'break' }">
          <svg viewBox="0 0 140 140" class="ring-svg" aria-hidden="true">
            <circle cx="70" cy="70" :r="RING_RADIUS" class="ring-track" />
            <circle
              cx="70"
              cy="70"
              :r="RING_RADIUS"
              class="ring-fill"
              :stroke-dasharray="RING_CIRCUMFERENCE"
              :stroke-dashoffset="ringDashOffset"
            />
          </svg>
          <div class="ring-center">
            <span class="phase-tag">{{ pomodoro.phase === 'work' ? '专注阶段' : '休息阶段' }}</span>
            <strong class="ring-digits">{{ formatCountdown(livePomoRemaining) }}</strong>
          </div>
        </div>

        <div class="pomo-side">
          <div class="pomo-actions">
            <Button variant="default" size="sm" class="btn primary" type="button" @click="onPomoToggle">
              <Icon :name="pomodoro.running ? 'pause' : 'play'" :size="14" />
              {{ pomodoro.running ? '暂停' : '开始专注' }}
            </Button>
            <Button variant="outline" size="sm" type="button" @click="onPomoReset">
              <Icon name="refresh" :size="14" /> 重置
            </Button>
            <Button variant="outline" size="sm" type="button" @click="onPomoSkip">
              切换{{ pomodoro.phase === 'work' ? '休息' : '专注' }}
            </Button>
          </div>

          <div class="pomo-config">
            <label class="cfg-item">
              <span>专注时长</span>
              <div class="num-unit">
                <input
                  type="number"
                  min="5"
                  max="90"
                  :value="clockStyle.pomo_work_min"
                  @change="emit('update-style', { pomo_work_min: clampNum(($event.target as HTMLInputElement).value, 5, 90, 25) })"
                />
                <span>分钟</span>
              </div>
            </label>
            <label class="cfg-item">
              <span>休息时长</span>
              <div class="num-unit">
                <input
                  type="number"
                  min="1"
                  max="30"
                  :value="clockStyle.pomo_break_min"
                  @change="emit('update-style', { pomo_break_min: clampNum(($event.target as HTMLInputElement).value, 1, 30, 5) })"
                />
                <span>分钟</span>
              </div>
            </label>
          </div>

          <p class="hint">番茄钟由插件后台驱动，与桌面「番茄钟」悬浮窗及侧边栏预览实时双向同步。</p>
        </div>
      </div>
    </section>

    <!-- Quick Countdown Timers -->
    <section class="panel">
      <div class="panel-head">
        <h3>快捷倒计时</h3>
        <span class="sub-hint">到点自动发送提醒通知，卡片皮肤下同步展示</span>
      </div>

      <div class="quick-pills">
        <button
          v-for="m in [3, 5, 10, 15, 25, 30]"
          :key="m"
          type="button"
          class="quick-pill"
          @click="startQuickTimer(m)"
        >
          + {{ m }} 分钟
        </button>
      </div>

      <form class="custom-timer-row" @submit.prevent="startCustomTimer">
        <input
          v-model="customLabel"
          type="text"
          maxlength="40"
          placeholder="倒计时备注（可选，例如：泡茶 / 编译等待）"
          class="timer-label-input"
        />
        <div class="num-unit">
          <input v-model.number="customMinutes" type="number" min="1" max="1440" />
          <span>分</span>
        </div>
        <Button variant="default" size="sm" class="btn primary" type="submit">
          <Icon name="play" :size="13" /> 启动
        </Button>
      </form>

      <div v-if="timers.length > 0" class="timer-list">
        <div v-for="t in timers" :key="t.id" class="timer-card" :class="{ running: t.running }">
          <div class="timer-info">
            <div class="timer-top">
              <strong>{{ formatCountdown(liveTimerRemaining(t)) }}</strong>
              <span class="timer-name">{{ t.label }}</span>
            </div>
            <div class="timer-bar">
              <div
                class="timer-fill"
                :style="{ width: `${Math.round((1 - liveTimerRemaining(t) / Math.max(1, t.total_secs)) * 100)}%` }"
              />
            </div>
          </div>
          <div class="timer-btns">
            <button type="button" class="icon-btn" :title="t.running ? '暂停' : '继续'" @click="toggleTimer(t.id)">
              <Icon :name="t.running ? 'pause' : 'play'" :size="14" />
            </button>
            <button type="button" class="icon-btn" title="重置" @click="resetTimer(t.id)">
              <Icon name="refresh" :size="14" />
            </button>
            <button type="button" class="icon-btn danger" title="移除" @click="removeTimer(t.id)">
              <Icon name="trash" :size="14" />
            </button>
          </div>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.focus-tab {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 15px 17px;
  border-radius: 13px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
}
.panel-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.panel-head h3 {
  margin: 0;
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text);
}
.sub-hint {
  font-size: 11.5px;
  color: var(--text-muted);
}
.rounds-badge {
  padding: 2px 9px;
  border-radius: 999px;
  border: 1px solid color-mix(in srgb, var(--primary) 32%, var(--border));
  background: color-mix(in srgb, var(--primary) 10%, transparent);
  color: var(--primary);
  font-size: 11.5px;
  font-weight: 600;
}
.pomo-body {
  display: flex;
  align-items: center;
  gap: 22px;
  flex-wrap: wrap;
}
.ring-wrap {
  position: relative;
  width: 140px;
  height: 140px;
  flex: none;
  display: grid;
  place-items: center;
}
.ring-svg {
  width: 140px;
  height: 140px;
  transform: rotate(-90deg);
}
.ring-track {
  fill: none;
  stroke: color-mix(in srgb, var(--border) 75%, transparent);
  stroke-width: 7;
}
.ring-fill {
  fill: none;
  stroke: var(--primary);
  stroke-width: 7;
  stroke-linecap: round;
  transition: stroke-dashoffset 0.35s linear, stroke 0.2s ease;
}
.ring-wrap.break .ring-fill {
  stroke: #10b981;
}
.ring-center {
  position: absolute;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 2px;
}
.phase-tag {
  font-size: 11px;
  color: var(--text-muted);
}
.ring-digits {
  font-size: 26px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  color: var(--text);
}
.pomo-side {
  flex: 1;
  min-width: 240px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.pomo-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.pomo-config {
  display: flex;
  align-items: center;
  gap: 18px;
  flex-wrap: wrap;
}
.cfg-item {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  color: var(--text-muted);
}
.num-unit {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 12px;
  color: var(--text-muted);
}
.num-unit input {
  width: 60px;
  padding: 5px 8px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12.5px;
  outline: none;
}
.num-unit input:focus { border-color: var(--primary); }
.hint {
  margin: 0;
  font-size: 11.5px;
  color: var(--text-muted);
  line-height: 1.5;
}
.quick-pills {
  display: flex;
  flex-wrap: wrap;
  gap: 7px;
}
.quick-pill {
  padding: 5px 12px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12px;
  font-weight: 550;
  cursor: pointer;
  transition: border-color 0.15s, background-color 0.15s;
}
.quick-pill:hover {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 10%, var(--surface));
  color: var(--primary);
}
.custom-timer-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.timer-label-input {
  flex: 1;
  min-width: 180px;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12.5px;
  outline: none;
}
.timer-label-input:focus { border-color: var(--primary); }
.timer-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.timer-card {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 13px;
  border-radius: 10px;
  border: 1px solid var(--border);
  background: var(--surface);
}
.timer-card.running {
  border-color: color-mix(in srgb, var(--primary) 40%, var(--border));
}
.timer-info {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.timer-top {
  display: flex;
  align-items: baseline;
  gap: 10px;
}
.timer-top strong {
  font-size: 18px;
  font-weight: 700;
  font-variant-numeric: tabular-nums;
  color: var(--text);
}
.timer-name {
  font-size: 12.5px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.timer-bar {
  height: 4px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--border) 65%, transparent);
  overflow: hidden;
}
.timer-fill {
  height: 100%;
  border-radius: 999px;
  background: var(--primary);
  transition: width 0.35s linear;
}
.timer-btns {
  display: flex;
  align-items: center;
  gap: 4px;
}
.icon-btn {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
}
.icon-btn:hover {
  background: var(--surface-container);
  color: var(--text);
}
.icon-btn.danger:hover {
  color: var(--danger, #ef4444);
}
.btn.primary {
  background: var(--primary);
  border-color: var(--primary);
  color: var(--primary-foreground);
}
</style>
