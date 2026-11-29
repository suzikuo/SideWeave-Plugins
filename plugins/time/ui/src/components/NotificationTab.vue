<script setup lang="ts">
import { ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '../../../../ui-sdk/Icon.vue'
import {
  timeSaveNotificationDuration,
  timeSaveNotificationMethod,
  timeSetAlarmClockFlash,
  timeTestNotify,
  type NotificationMethod
} from '../api'

const props = defineProps<{
  notificationMethod: NotificationMethod
  notificationDurationSecs: number
  alarmClockFlashEnabled: boolean
}>()

const emit = defineEmits<{
  (e: 'update:notificationMethod', value: NotificationMethod): void
  (e: 'update:notificationDurationSecs', value: number): void
  (e: 'update:alarmClockFlashEnabled', value: boolean): void
  (e: 'toast', message: string, kind: 'info' | 'error' | 'success'): void
}>()

const testing = ref(false)

async function changeMethod(method: NotificationMethod) {
  try {
    await timeSaveNotificationMethod(method)
    emit('update:notificationMethod', method)
    const labels: Record<NotificationMethod, string> = {
      native: 'Windows 系统通知',
      desktop: '宿主桌面卡片',
      sidebar: '侧边栏气泡'
    }
    emit('toast', `通知方式已切换为${labels[method]}`, 'success')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function changeDuration(durationSecs: number) {
  if (!Number.isInteger(durationSecs) || durationSecs < 3 || durationSecs > 60) return
  try {
    const saved = await timeSaveNotificationDuration(durationSecs)
    emit('update:notificationDurationSecs', saved)
    emit('toast', `宿主通知将显示 ${saved} 秒`, 'success')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function toggleFlash(enabled: boolean) {
  try {
    const saved = await timeSetAlarmClockFlash(enabled)
    emit('update:alarmClockFlashEnabled', saved)
    emit('toast', saved ? '已开启闹钟悬浮窗闪烁' : '已关闭闹钟悬浮窗闪烁', 'success')
  } catch (e) {
    emit('toast', String(e), 'error')
  }
}

async function sendTest() {
  if (testing.value) return
  testing.value = true
  try {
    await timeTestNotify()
    emit('toast', '测试通知已发送', 'success')
  } catch (e) {
    emit('toast', String(e), 'error')
  } finally {
    testing.value = false
  }
}
</script>

<template>
  <section class="panel">
    <div class="row">
      <div class="meta">
        <span class="title">通知方式</span>
        <span class="desc">应用于所有闹钟、番茄钟阶段切换与快捷倒计时</span>
      </div>
      <div class="segmented" role="group" aria-label="通知方式">
        <button
          type="button"
          :class="{ on: props.notificationMethod === 'native' }"
          @click="changeMethod('native')"
        >
          Windows 通知
        </button>
        <button
          type="button"
          :class="{ on: props.notificationMethod === 'desktop' }"
          @click="changeMethod('desktop')"
        >
          桌面卡片
        </button>
        <button
          type="button"
          :class="{ on: props.notificationMethod === 'sidebar' }"
          @click="changeMethod('sidebar')"
        >
          侧边栏气泡
        </button>
      </div>
    </div>

    <div class="row">
      <div class="meta">
        <span class="title">通知停留时长</span>
        <span class="desc">仅对宿主桌面卡片和侧边栏气泡生效；Windows 通知由系统管理</span>
      </div>
      <select
        class="duration-select"
        :value="props.notificationDurationSecs"
        aria-label="通知停留时长"
        @change="changeDuration(Number(($event.target as HTMLSelectElement).value))"
      >
        <option v-for="seconds in [3, 5, 8, 10, 12, 15, 20, 30, 45, 60]" :key="seconds" :value="seconds">
          {{ seconds }} 秒
        </option>
      </select>
    </div>

    <div class="row">
      <div class="meta">
        <span class="title">悬浮钟闪烁提醒</span>
        <span class="desc">闹钟响铃前最后一分钟与触发时闪烁悬浮钟数字及边框</span>
      </div>
      <label class="switch">
        <input
          type="checkbox"
          :checked="props.alarmClockFlashEnabled"
          @change="toggleFlash(($event.target as HTMLInputElement).checked)"
        />
        <span class="slider" />
      </label>
    </div>

    <div class="row test-row">
      <div class="meta">
        <span class="title">验证通知通道</span>
        <span class="desc">立即发送一条测试提醒，检查权限与显示效果</span>
      </div>
      <Button variant="outline" size="sm" type="button" :disabled="testing" @click="sendTest">
        <Icon name="bell" :size="14" />
        {{ testing ? '发送中…' : '发送测试通知' }}
      </Button>
    </div>
  </section>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  border-radius: 13px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  overflow: hidden;
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 14px 17px;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
}
.row:last-child {
  border-bottom: 0;
}
.meta {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.title {
  font-size: 13px;
  font-weight: 550;
  color: var(--text);
}
.desc {
  font-size: 11.5px;
  color: var(--text-muted);
  line-height: 1.45;
}
.segmented {
  display: inline-flex;
  flex: none;
  gap: 2px;
  padding: 3px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--border) 45%, transparent);
}
.segmented button {
  padding: 5px 12px;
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
.duration-select {
  min-width: 100px;
  padding: 6px 24px 6px 10px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--surface);
  color: var(--text);
  font: inherit;
  font-size: 12.5px;
}
.switch {
  position: relative;
  display: inline-block;
  width: 34px;
  height: 19px;
  flex: none;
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
</style>
