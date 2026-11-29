<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '../../../../ui-sdk/Icon.vue'
import {
  WEEKDAY_CHIP_ORDER,
  WEEKDAY_LABELS,
  formatAlarmTime,
  formatRemaining,
  formatWeekdays,
  timeAddAlarm,
  timeRemoveAlarm,
  timeUpdateAlarm,
  type Alarm,
  type AlarmInput,
  type AlarmRule
} from '../api'

const props = defineProps<{
  alarms: Alarm[]
  now: Date
}>()

const emit = defineEmits<{
  (e: 'refresh'): void
  (e: 'toast', message: string, kind: 'info' | 'error' | 'success'): void
}>()

interface AlarmForm {
  label: string
  ruleType: 'time' | 'interval'
  time: string
  weekdays: number[]
  intervalMinutes: number
  nextFireAt: string
  message: string
  enabled: boolean
}

function toLocalDateTimeInput(date: Date): string {
  const local = new Date(date.getTime() - date.getTimezoneOffset() * 60_000)
  return local.toISOString().slice(0, 16)
}

function intervalStartFallback(minutes = 30): string {
  const startAtMinute = Math.ceil((Date.now() + minutes * 60_000) / 60_000)
  return toLocalDateTimeInput(new Date(startAtMinute * 60_000))
}

function nextHourFallback(): string {
  const next = new Date()
  next.setMinutes(0, 0, 0)
  next.setHours(next.getHours() + 1)
  return toLocalDateTimeInput(next)
}

function defaultForm(ruleType: AlarmForm['ruleType'] = 'time'): AlarmForm {
  return {
    label: '',
    ruleType,
    time: '08:00',
    weekdays: [],
    intervalMinutes: 30,
    nextFireAt: intervalStartFallback(30),
    message: '时间到了，休息一下吧。',
    enabled: true
  }
}

const showDialog = ref(false)
const editingId = ref<string | null>(null)
const form = ref<AlarmForm>(defaultForm())
const pendingDeleteId = ref<string | null>(null)
let deleteResetTimer = 0

function alarmNextUnix(alarm: Alarm): number | null {
  if (!alarm.enabled) return null
  if (alarm.rule.type === 'interval') return alarm.rule.next_fire_at_secs
  const current = props.now
  const base = new Date(current)
  base.setSeconds(0, 0)
  base.setHours(alarm.rule.hour, alarm.rule.minute, 0, 0)
  for (let offset = 0; offset <= 7; offset += 1) {
    const candidate = new Date(base)
    candidate.setDate(base.getDate() + offset)
    const weekdays = alarm.rule.weekdays
    if ((weekdays.length === 0 || weekdays.includes(candidate.getDay())) && candidate >= current) {
      return Math.floor(candidate.getTime() / 1000)
    }
  }
  return null
}

const sortedAlarms = computed(() =>
  [...props.alarms].sort((a, b) => {
    const ka = alarmNextUnix(a) ?? Number.MAX_SAFE_INTEGER
    const kb = alarmNextUnix(b) ?? Number.MAX_SAFE_INTEGER
    return ka - kb
  })
)

function alarmTimeLabel(alarm: Alarm): string {
  if (alarm.rule.type === 'time') return formatAlarmTime(alarm.rule)
  const at = new Date(alarm.rule.next_fire_at_secs * 1000)
  return formatAlarmTime({ hour: at.getHours(), minute: at.getMinutes() })
}

function alarmRuleLabel(alarm: Alarm): string {
  if (alarm.rule.type === 'time') return formatWeekdays(alarm.rule.weekdays)
  const minutes = alarm.rule.interval_minutes
  if (minutes < 60) return `每 ${minutes} 分钟`
  if (minutes < 1440 && minutes % 60 === 0) return `每 ${minutes / 60} 小时`
  if (minutes === 1440) return '每 24 小时'
  return `每 ${minutes} 分钟`
}

function alarmRemainingLabel(alarm: Alarm): string {
  const nextAt = alarmNextUnix(alarm)
  if (!nextAt) return '已停用'
  const secs = Math.max(0, nextAt - Math.floor(props.now.getTime() / 1000))
  return `${formatRemaining(secs)}后`
}

function openAdd(preset: 'time' | 'hourly' | 'interval' | 'hydrate' = 'time') {
  editingId.value = null
  const nextForm = defaultForm(preset === 'time' ? 'time' : 'interval')
  if (preset === 'hourly') {
    nextForm.label = '整点报时'
    nextForm.intervalMinutes = 60
    nextForm.nextFireAt = nextHourFallback()
    nextForm.message = '现在是 {time}。'
  } else if (preset === 'hydrate') {
    nextForm.label = '喝水 / 起身活动'
    nextForm.intervalMinutes = 45
    nextForm.nextFireAt = intervalStartFallback(45)
    nextForm.message = '已经工作一段时间了，喝口水、活动下肩颈吧。'
  } else if (preset === 'interval') {
    nextForm.label = '间隔提醒'
  }
  form.value = nextForm
  showDialog.value = true
}

function openEdit(a: Alarm) {
  editingId.value = a.id
  const nextForm = defaultForm(a.rule.type)
  nextForm.label = a.label
  nextForm.enabled = a.enabled
  if (a.rule.type === 'time') {
    nextForm.time = formatAlarmTime(a.rule)
    nextForm.weekdays = [...a.rule.weekdays]
  } else {
    nextForm.intervalMinutes = a.rule.interval_minutes
    nextForm.nextFireAt =
      a.rule.next_fire_at_secs > Math.floor(Date.now() / 1000)
        ? toLocalDateTimeInput(new Date(a.rule.next_fire_at_secs * 1000))
        : intervalStartFallback(a.rule.interval_minutes)
    nextForm.message = a.rule.message
  }
  form.value = nextForm
  showDialog.value = true
}

function setRepeatPreset(preset: 'once' | 'daily' | 'weekdays' | 'weekend') {
  const values: Record<typeof preset, number[]> = {
    once: [],
    daily: [0, 1, 2, 3, 4, 5, 6],
    weekdays: [1, 2, 3, 4, 5],
    weekend: [0, 6]
  }
  form.value.weekdays = [...values[preset]]
}

function toggleWeekday(d: number) {
  const list = form.value.weekdays
  const i = list.indexOf(d)
  if (i >= 0) list.splice(i, 1)
  else list.push(d)
}

async function save() {
  let rule: AlarmRule
  if (form.value.ruleType === 'time') {
    const [h, m] = form.value.time.split(':').map(Number)
    if (!Number.isFinite(h) || !Number.isFinite(m) || h! > 23 || m! > 59) {
      emit('toast', '请选择有效的闹钟时间', 'error')
      return
    }
    rule = {
      type: 'time',
      hour: h!,
      minute: m!,
      weekdays: [...new Set(form.value.weekdays)].sort((a, b) => a - b)
    }
  } else {
    const minutes = Math.floor(Number(form.value.intervalMinutes))
    if (!Number.isFinite(minutes) || minutes < 1 || minutes > 10_080) {
      emit('toast', '间隔需设置为 1 到 10080 分钟（7 天）', 'error')
      return
    }
    const nextFireAt = new Date(form.value.nextFireAt).getTime()
    if (!Number.isFinite(nextFireAt) || (form.value.enabled && nextFireAt <= Date.now())) {
      emit('toast', '启用规则时，请选择一个未来的首次提醒时间', 'error')
      return
    }
    rule = {
      type: 'interval',
      interval_minutes: minutes,
      next_fire_at_secs: Math.floor(nextFireAt / 1000),
      message: form.value.message.trim() || '时间到了，休息一下吧。'
    }
  }
  const input: AlarmInput = {
    label: form.value.label.trim() || (rule.type === 'interval' ? '间隔提醒' : '闹钟'),
    rule,
    enabled: form.value.enabled
  }
  try {
    if (editingId.value) {
      await timeUpdateAlarm(editingId.value, input)
      emit('toast', '闹钟已更新', 'success')
    } else {
      await timeAddAlarm(input)
      emit('toast', '闹钟已添加', 'success')
    }
    showDialog.value = false
    emit('refresh')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function toggleEnabled(a: Alarm) {
  const rule: AlarmRule =
    a.rule.type === 'interval' &&
    !a.enabled &&
    a.rule.next_fire_at_secs <= Math.floor(Date.now() / 1000)
      ? {
          ...a.rule,
          next_fire_at_secs: Math.floor(Date.now() / 1000) + a.rule.interval_minutes * 60
        }
      : a.rule
  try {
    await timeUpdateAlarm(a.id, {
      label: a.label,
      rule,
      enabled: !a.enabled
    })
    emit('refresh')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function handleDelete(a: Alarm) {
  if (pendingDeleteId.value !== a.id) {
    pendingDeleteId.value = a.id
    window.clearTimeout(deleteResetTimer)
    deleteResetTimer = window.setTimeout(() => {
      pendingDeleteId.value = null
    }, 3000)
    return
  }
  pendingDeleteId.value = null
  window.clearTimeout(deleteResetTimer)
  try {
    await timeRemoveAlarm(a.id)
    emit('toast', `已删除「${a.label}」`, 'info')
    emit('refresh')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && showDialog.value) {
    event.preventDefault()
    event.stopPropagation()
    showDialog.value = false
  }
}

onMounted(() => window.addEventListener('keydown', onKeydown, true))
onUnmounted(() => {
  window.removeEventListener('keydown', onKeydown, true)
  window.clearTimeout(deleteResetTimer)
})
</script>

<template>
  <div class="alarms-tab">
    <div class="preset-grid">
      <button type="button" class="preset-card" @click="openAdd('hourly')">
        <span class="preset-title"><Icon name="clock" :size="15" /> 整点报时</span>
        <span class="preset-desc">下个整点起，每 60 分钟提醒</span>
      </button>
      <button type="button" class="preset-card" @click="openAdd('hydrate')">
        <span class="preset-title"><Icon name="bell" :size="15" /> 喝水 / 久坐</span>
        <span class="preset-desc">每 45 分钟温和提醒起身休息</span>
      </button>
      <button type="button" class="preset-card" @click="openAdd('interval')">
        <span class="preset-title"><Icon name="refresh" :size="15" /> 自定义间隔</span>
        <span class="preset-desc">自由设置周期、开始时间与文案</span>
      </button>
    </div>

    <div class="list-header">
      <span class="section-title">所有闹钟（{{ sortedAlarms.length }}）</span>
      <Button variant="default" size="sm" class="btn primary" type="button" @click="openAdd('time')">
        <Icon name="plus" :size="14" /> 新建闹钟
      </Button>
    </div>

    <div v-if="sortedAlarms.length === 0" class="empty-box">
      <Icon name="bell" :size="24" />
      <strong>还没有闹钟</strong>
      <p>点击上方预设模板或「新建闹钟」创建你的第一个提醒。</p>
    </div>

    <div v-else class="alarm-list">
      <article
        v-for="a in sortedAlarms"
        :key="a.id"
        class="alarm-card"
        :class="{ off: !a.enabled }"
      >
        <div class="alarm-time">
          <strong>{{ alarmTimeLabel(a) }}</strong>
          <small>{{ alarmRemainingLabel(a) }}</small>
        </div>
        <div class="alarm-meta">
          <div class="alarm-label">{{ a.label || '闹钟' }}</div>
          <div class="alarm-sub">
            <span class="rule-badge">{{ alarmRuleLabel(a) }}</span>
            <span v-if="a.rule.type === 'interval'" class="rule-msg">{{ a.rule.message }}</span>
          </div>
        </div>
        <div class="alarm-actions">
          <label class="switch" :title="a.enabled ? '停用' : '启用'">
            <input type="checkbox" :checked="a.enabled" @change="toggleEnabled(a)" />
            <span class="slider" />
          </label>
          <button type="button" class="icon-btn" title="编辑" @click="openEdit(a)">
            <Icon name="pencil" :size="14" />
          </button>
          <button
            type="button"
            class="icon-btn danger"
            :class="{ confirming: pendingDeleteId === a.id }"
            :title="pendingDeleteId === a.id ? '再次点击确认删除' : '删除'"
            @click="handleDelete(a)"
          >
            <Icon v-if="pendingDeleteId !== a.id" name="trash" :size="14" />
            <span v-else class="confirm-text">确认</span>
          </button>
        </div>
      </article>
    </div>

    <Teleport to="body">
      <div v-if="showDialog" class="mask" @click.self="showDialog = false">
        <div class="dialog" role="dialog" aria-modal="true" :aria-label="editingId ? '编辑闹钟' : '新建闹钟'">
          <h2>{{ editingId ? '编辑闹钟' : '新建闹钟' }}</h2>

          <div class="field">
            <span>规则类型</span>
            <div class="segmented">
              <button type="button" :class="{ on: form.ruleType === 'time' }" @click="form.ruleType = 'time'">指定时间</button>
              <button type="button" :class="{ on: form.ruleType === 'interval' }" @click="form.ruleType = 'interval'">间隔重复</button>
            </div>
          </div>

          <template v-if="form.ruleType === 'time'">
            <label class="field">
              <span>触发时间 *</span>
              <input v-model="form.time" type="time" required />
            </label>

            <div class="field">
              <span>重复日期</span>
              <div class="repeat-presets">
                <button type="button" class="chip" @click="setRepeatPreset('once')">仅一次</button>
                <button type="button" class="chip" @click="setRepeatPreset('daily')">每天</button>
                <button type="button" class="chip" @click="setRepeatPreset('weekdays')">工作日</button>
                <button type="button" class="chip" @click="setRepeatPreset('weekend')">周末</button>
              </div>
              <div class="chips">
                <button
                  v-for="d in WEEKDAY_CHIP_ORDER"
                  :key="d"
                  type="button"
                  class="chip"
                  :class="{ on: form.weekdays.includes(d) }"
                  @click="toggleWeekday(d)"
                >
                  {{ WEEKDAY_LABELS[d] }}
                </button>
              </div>
            </div>
          </template>

          <template v-else>
            <label class="field">
              <span>每隔多少分钟 *</span>
              <input v-model.number="form.intervalMinutes" type="number" min="1" max="10080" required />
              <small>支持 1 分钟到 7 天，首次提醒按下方时间触发。</small>
            </label>
            <label class="field">
              <span>首次提醒时间 *</span>
              <input v-model="form.nextFireAt" type="datetime-local" required />
            </label>
            <label class="field">
              <span>提醒内容</span>
              <input v-model="form.message" type="text" maxlength="100" placeholder="时间到了，休息一下吧。" />
              <small>可用 {time} 自动插入触发时的当前时间。</small>
            </label>
          </template>

          <label class="field">
            <span>标签</span>
            <input v-model="form.label" type="text" placeholder="例如：起床 / 会议提醒" maxlength="100" />
          </label>

          <label class="check">
            <input v-model="form.enabled" type="checkbox" />
            <span>启用此闹钟</span>
          </label>

          <footer class="dialog-foot">
            <Button variant="outline" size="sm" type="button" @click="showDialog = false">取消</Button>
            <Button variant="default" size="sm" class="btn primary" type="button" @click="save">保存</Button>
          </footer>
        </div>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.alarms-tab {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.preset-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
}
@media (max-width: 640px) {
  .preset-grid { grid-template-columns: 1fr; }
}
.preset-card {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 11px 13px;
  border: 1px solid var(--border);
  border-radius: 11px;
  background: var(--surface-subtle);
  color: var(--text);
  text-align: left;
  cursor: pointer;
  transition: border-color 0.15s, background-color 0.15s;
}
.preset-card:hover {
  border-color: color-mix(in srgb, var(--primary) 50%, var(--border));
  background: color-mix(in srgb, var(--primary) 8%, var(--surface-subtle));
}
.preset-title {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  font-weight: 600;
}
.preset-desc {
  font-size: 11.5px;
  color: var(--text-muted);
}
.list-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}
.section-title {
  font-size: 13px;
  font-weight: 600;
  color: var(--text);
}
.empty-box {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  padding: 36px 20px;
  border-radius: 12px;
  border: 1px dashed var(--border);
  color: var(--text-muted);
  text-align: center;
}
.empty-box strong {
  font-size: 13.5px;
  color: var(--text);
}
.empty-box p {
  margin: 0;
  font-size: 12px;
}
.alarm-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.alarm-card {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 12px 15px;
  border-radius: 12px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  transition: border-color 0.15s, opacity 0.15s;
}
.alarm-card:hover {
  border-color: var(--border-strong);
}
.alarm-card.off {
  opacity: 0.58;
}
.alarm-time {
  display: flex;
  flex-direction: column;
  min-width: 78px;
}
.alarm-time strong {
  font-size: 22px;
  font-weight: 700;
  line-height: 1.1;
  font-variant-numeric: tabular-nums;
  color: var(--text);
}
.alarm-time small {
  margin-top: 2px;
  font-size: 11px;
  color: var(--text-muted);
}
.alarm-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.alarm-label {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.alarm-sub {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.rule-badge {
  flex: none;
  padding: 1px 7px;
  border-radius: 5px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text-muted);
  font-size: 11px;
}
.rule-msg {
  font-size: 11.5px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.alarm-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}
.switch {
  position: relative;
  display: inline-block;
  width: 34px;
  height: 19px;
  cursor: pointer;
}
.switch input { display: none; }
.switch .slider {
  position: absolute;
  inset: 0;
  border-radius: 999px;
  background: var(--border);
  transition: background 0.18s;
}
.switch .slider::before {
  content: '';
  position: absolute;
  top: 2.5px;
  left: 3px;
  width: 14px;
  height: 14px;
  border-radius: 50%;
  background: #fff;
  transition: transform 0.18s;
}
.switch input:checked + .slider { background: var(--primary); }
.switch input:checked + .slider::before {
  transform: translateX(14px);
  background: var(--primary-foreground);
}
.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 28px;
  height: 28px;
  padding: 0 6px;
  border: 1px solid transparent;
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
.icon-btn.danger.confirming {
  border-color: var(--danger, #ef4444);
  background: var(--danger, #ef4444);
  color: #fff;
}
.confirm-text {
  font-size: 11px;
  font-weight: 600;
}
.btn.primary {
  background: var(--primary);
  border-color: var(--primary);
  color: var(--primary-foreground);
}

/* Modal */
.mask {
  position: fixed;
  inset: 0;
  z-index: 200;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgb(0 0 0 / 48%);
  backdrop-filter: blur(3px);
}
.dialog {
  width: min(440px, calc(100vw - 40px));
  max-height: calc(100vh - 40px);
  overflow: auto;
  padding: 20px;
  border-radius: 14px;
  border: 1px solid var(--border);
  background: var(--surface);
  box-shadow: var(--shadow);
}
.dialog h2 {
  margin: 0 0 14px;
  font-size: 15px;
  font-weight: 650;
}
.field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  margin-bottom: 12px;
  font-size: 12px;
  color: var(--text-muted);
}
.field input {
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text);
  color-scheme: light dark;
  outline: none;
  font-size: 13px;
}
.field input:focus { border-color: var(--primary); }
.field small { font-size: 11px; color: var(--text-muted); }
.segmented {
  display: inline-flex;
  align-self: flex-start;
  gap: 2px;
  padding: 3px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--border) 45%, transparent);
}
.segmented button {
  padding: 5px 14px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  font-size: 12px;
  cursor: pointer;
}
.segmented button.on {
  background: var(--surface);
  color: var(--text);
  font-weight: 600;
}
.repeat-presets, .chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.repeat-presets { margin-bottom: 4px; }
.chip {
  padding: 4px 10px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-size: 12px;
  cursor: pointer;
}
.chip.on {
  border-color: var(--primary);
  background: color-mix(in srgb, var(--primary) 20%, transparent);
  color: var(--text);
}
.check {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 14px;
  font-size: 12.5px;
  color: var(--text);
}
.check input { accent-color: var(--primary); }
.dialog-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
