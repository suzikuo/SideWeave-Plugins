<script setup lang="ts">
import { computed, ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '../../../../ui-sdk/Icon.vue'
import RangeSlider from '../../../../ui-sdk/RangeSlider.vue'
import { FULL_WEEKDAY_LABELS, formatCountdown, pad2, type ClockStyle, type PomodoroSnapshot } from '../api'

const props = defineProps<{
  clockStyle: ClockStyle
  pomodoro: PomodoroSnapshot
  now: Date
}>()

const emit = defineEmits<{
  (e: 'update-style', patch: Partial<ClockStyle>): void
  (e: 'reset-position'): void
}>()

const previewBackdrop = ref<'dark' | 'light' | 'wallpaper'>('wallpaper')

const SKINS = [
  { id: 'mini', label: '极简', desc: '无底板透明数字 + 柔和投影' },
  { id: 'card', label: '卡片', desc: '抗锯齿圆角卡片 + 日期星期与倒计时' },
  { id: 'pomodoro', label: '番茄钟', desc: '进度条 + 开始/重置/跳过交互控制' }
] as const

const FONT_WEIGHTS = [
  { value: 400, label: '细' },
  { value: 500, label: '中' },
  { value: 700, label: '粗' }
] as const

const THEME_MODES = [
  { value: 'auto', label: '跟随系统' },
  { value: 'dark', label: '深色' },
  { value: 'light', label: '浅色' }
] as const

const COLOR_SWATCHES = [
  { value: 'accent', label: '自动', bg: '' },
  { value: '#ffffff', label: '纯白', bg: '#ffffff' },
  { value: '#181c24', label: '墨黑', bg: '#181c24' },
  { value: '#3b82f6', label: '晴空蓝', bg: '#3b82f6' },
  { value: '#10b981', label: '翡翠绿', bg: '#10b981' },
  { value: '#f59e0b', label: '琥珀金', bg: '#f59e0b' },
  { value: '#f43f5e', label: '珊瑚红', bg: '#f43f5e' },
  { value: '#a855f7', label: '星云紫', bg: '#a855f7' }
] as const

const customColor = computed(() =>
  props.clockStyle.color === 'accent' ? '#3b82f6' : props.clockStyle.color
)

const previewIsDark = computed(() => {
  if (props.clockStyle.theme_mode === 'dark') return true
  if (props.clockStyle.theme_mode === 'light') return false
  return previewBackdrop.value !== 'light'
})

const previewDigitColor = computed(() => {
  if (props.clockStyle.color !== 'accent') return props.clockStyle.color
  return previewIsDark.value ? '#f4f6fa' : '#181c24'
})

const previewTimeText = computed(() => {
  const h = pad2(props.now.getHours())
  const m = pad2(props.now.getMinutes())
  const s = pad2(props.now.getSeconds())
  return props.clockStyle.mini_time_format === 'hms' ? `${h}:${m}:${s}` : `${h}:${m}`
})

const previewDateText = computed(() => {
  const m = props.now.getMonth() + 1
  const d = props.now.getDate()
  const wd = FULL_WEEKDAY_LABELS[props.now.getDay()] ?? ''
  return `${m}月${d}日 · ${wd}`
})

const previewCardStyle = computed(() => {
  const dark = previewIsDark.value
  const bgOp = Math.round(props.clockStyle.background_opacity * 100)
  const bgRgb = dark ? '18, 20, 26' : '248, 250, 253'
  const borderRgb = dark ? '62, 68, 82' : '204, 212, 224'
  return {
    backgroundColor: `rgba(${bgRgb}, ${bgOp / 100})`,
    borderColor: `rgba(${borderRgb}, ${Math.max(0.25, bgOp / 100) * 0.85})`,
    color: dark ? '#ecf0f6' : '#181c24'
  }
})

const previewScale = computed(() => Math.min(1.15, Math.max(0.65, props.clockStyle.scale * 0.85)))
</script>

<template>
  <div class="style-tab">
    <!-- Live WYSIWYG Preview Stage -->
    <section class="preview-stage" :class="`bg-${previewBackdrop}`">
      <div class="stage-bar">
        <span class="stage-title">实时效果预览（GDI+ 抗锯齿渲染）</span>
        <div class="backdrop-switch">
          <button type="button" :class="{ on: previewBackdrop === 'wallpaper' }" @click="previewBackdrop = 'wallpaper'">壁纸</button>
          <button type="button" :class="{ on: previewBackdrop === 'dark' }" @click="previewBackdrop = 'dark'">深底</button>
          <button type="button" :class="{ on: previewBackdrop === 'light' }" @click="previewBackdrop = 'light'">浅底</button>
        </div>
      </div>

      <div class="stage-canvas">
        <div
          class="preview-widget"
          :class="[`skin-${clockStyle.skin}`, { vertical: clockStyle.skin === 'mini' && clockStyle.mini_layout === 'vertical' }]"
          :style="[
            clockStyle.skin !== 'mini' ? previewCardStyle : {},
            { transform: `scale(${previewScale})` }
          ]"
        >
          <div class="widget-inner" :style="{ opacity: clockStyle.content_opacity }">
            <template v-if="clockStyle.skin === 'mini'">
              <div
                v-if="clockStyle.mini_layout === 'vertical'"
                class="mini-v"
                :style="{ color: previewDigitColor, fontWeight: clockStyle.font_weight }"
              >
                <span>{{ pad2(now.getHours()) }}</span>
                <span class="sep">:</span>
                <span>{{ pad2(now.getMinutes()) }}</span>
                <template v-if="clockStyle.mini_time_format === 'hms'">
                  <span class="sep">:</span>
                  <span>{{ pad2(now.getSeconds()) }}</span>
                </template>
              </div>
              <div
                v-else
                class="mini-h"
                :style="{ color: previewDigitColor, fontWeight: clockStyle.font_weight }"
              >
                {{ previewTimeText }}
              </div>
            </template>

            <template v-else-if="clockStyle.skin === 'card'">
              <div class="card-time" :style="{ color: previewDigitColor, fontWeight: clockStyle.font_weight }">
                {{ previewTimeText }}
              </div>
              <div class="card-sub">{{ previewDateText }}</div>
            </template>

            <template v-else>
              <div class="pomo-phase">{{ pomodoro.phase === 'work' ? '专注中' : '休息中' }} · 今日 {{ pomodoro.rounds_today }} 轮</div>
              <div class="pomo-digits" :style="{ color: previewDigitColor, fontWeight: clockStyle.font_weight }">
                {{ formatCountdown(pomodoro.remaining_secs) }}
              </div>
              <div class="pomo-bar"><span style="width: 38%" /></div>
              <div class="pomo-btns">
                <span class="mock-btn primary">{{ pomodoro.running ? '暂停' : '开始' }}</span>
                <span class="mock-btn">重置</span>
                <span class="mock-btn">跳过</span>
              </div>
            </template>
          </div>
        </div>
      </div>
    </section>

    <!-- Style Settings -->
    <section class="panel">
      <div class="row">
        <span class="label">悬浮钟皮肤</span>
        <div class="segmented" role="group" aria-label="悬浮钟皮肤">
          <button
            v-for="sk in SKINS"
            :key="sk.id"
            type="button"
            :class="{ on: clockStyle.skin === sk.id }"
            :title="sk.desc"
            @click="emit('update-style', { skin: sk.id })"
          >
            {{ sk.label }}
          </button>
        </div>
      </div>

      <div v-if="clockStyle.skin !== 'pomodoro'" class="row">
        <span class="label">时间格式</span>
        <div class="segmented" role="group" aria-label="时间格式">
          <button
            type="button"
            :class="{ on: clockStyle.mini_time_format === 'hm' }"
            @click="emit('update-style', { mini_time_format: 'hm' })"
          >
            时分
          </button>
          <button
            type="button"
            :class="{ on: clockStyle.mini_time_format === 'hms' }"
            @click="emit('update-style', { mini_time_format: 'hms' })"
          >
            时分秒
          </button>
        </div>
      </div>

      <div v-if="clockStyle.skin === 'mini'" class="row">
        <span class="label">排列方式</span>
        <div class="segmented" role="group" aria-label="排列方式">
          <button
            type="button"
            :class="{ on: clockStyle.mini_layout === 'horizontal' }"
            @click="emit('update-style', { mini_layout: 'horizontal' })"
          >
            横向
          </button>
          <button
            type="button"
            :class="{ on: clockStyle.mini_layout === 'vertical' }"
            @click="emit('update-style', { mini_layout: 'vertical' })"
          >
            纵向
          </button>
        </div>
      </div>

      <div class="row">
        <span class="label">主题风格</span>
        <div class="segmented" role="group" aria-label="悬浮钟主题">
          <button
            v-for="tm in THEME_MODES"
            :key="tm.value"
            type="button"
            :class="{ on: (clockStyle.theme_mode || 'auto') === tm.value }"
            @click="emit('update-style', { theme_mode: tm.value })"
          >
            {{ tm.label }}
          </button>
        </div>
      </div>

      <div class="row">
        <span class="label">数字字重</span>
        <div class="segmented" role="group" aria-label="数字字重">
          <button
            v-for="w in FONT_WEIGHTS"
            :key="w.value"
            type="button"
            :class="{ on: clockStyle.font_weight === w.value }"
            @click="emit('update-style', { font_weight: w.value })"
          >
            {{ w.label }}
          </button>
        </div>
      </div>

      <div class="row">
        <span class="label">数字颜色</span>
        <div class="swatches">
          <button
            v-for="sw in COLOR_SWATCHES"
            :key="sw.value"
            type="button"
            class="swatch"
            :class="{ on: clockStyle.color.toLowerCase() === sw.value, auto: sw.value === 'accent' }"
            :style="sw.bg ? { backgroundColor: sw.bg } : undefined"
            :title="sw.label"
            @click="emit('update-style', { color: sw.value })"
          >
            <template v-if="sw.value === 'accent'">自</template>
          </button>
          <input
            type="color"
            class="swatch picker"
            :value="customColor"
            title="自定义颜色"
            aria-label="自定义颜色"
            @input="emit('update-style', { color: ($event.target as HTMLInputElement).value })"
          />
        </div>
      </div>

      <div v-if="clockStyle.skin !== 'mini'" class="row">
        <span class="label">底板不透明度</span>
        <RangeSlider
          :model-value="clockStyle.background_opacity"
          :min="0"
          :max="1"
          :step="0.05"
          :format="(v: number) => `${Math.round(v * 100)}%`"
          aria-label="底板不透明度"
          @commit="(v: number) => emit('update-style', { background_opacity: v })"
        />
      </div>

      <div class="row">
        <span class="label">主体不透明度</span>
        <RangeSlider
          :model-value="clockStyle.content_opacity"
          :min="0.1"
          :max="1"
          :step="0.05"
          :format="(v: number) => `${Math.round(v * 100)}%`"
          aria-label="主体不透明度"
          @commit="(v: number) => emit('update-style', { content_opacity: v })"
        />
      </div>

      <div class="row">
        <span class="label">缩放大小</span>
        <RangeSlider
          :model-value="clockStyle.scale"
          :min="0.4"
          :max="2"
          :step="0.1"
          :format="(v: number) => `${Math.round(v * 100)}%`"
          aria-label="悬浮钟缩放大小"
          @commit="(v: number) => emit('update-style', { scale: v })"
        />
      </div>

      <div class="row footer-row">
        <p class="hint">
          未固定时支持左键拖动、右键打开原生快捷菜单；开启「固定穿透」后窗口完全透明穿透鼠标，可在本页顶部或侧边栏悬浮卡片一键恢复交互。
        </p>
        <Button variant="outline" size="sm" type="button" @click="emit('reset-position')">
          <Icon name="refresh" :size="13" /> 重置位置
        </Button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.style-tab {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.preview-stage {
  display: flex;
  flex-direction: column;
  border-radius: 13px;
  border: 1px solid var(--border);
  overflow: hidden;
}
.preview-stage.bg-wallpaper {
  background: radial-gradient(circle at 20% 20%, #2563eb55, transparent 55%),
    radial-gradient(circle at 80% 75%, #8b5cf655, transparent 55%),
    linear-gradient(135deg, #111827, #1f2937);
}
.preview-stage.bg-dark {
  background: #0d0f14;
}
.preview-stage.bg-light {
  background: linear-gradient(135deg, #e5e9f2, #f4f6fa);
}
.stage-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 8px 13px;
  background: rgb(0 0 0 / 24%);
  backdrop-filter: blur(6px);
}
.bg-light .stage-bar {
  background: rgb(255 255 255 / 65%);
}
.stage-title {
  font-size: 11.5px;
  font-weight: 550;
  color: rgb(255 255 255 / 85%);
}
.bg-light .stage-title {
  color: #334155;
}
.backdrop-switch {
  display: inline-flex;
  gap: 2px;
  padding: 2px;
  border-radius: 7px;
  background: rgb(0 0 0 / 25%);
}
.bg-light .backdrop-switch {
  background: rgb(15 23 42 / 10%);
}
.backdrop-switch button {
  padding: 2px 9px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: rgb(255 255 255 / 72%);
  font-size: 11px;
  cursor: pointer;
}
.bg-light .backdrop-switch button {
  color: #475569;
}
.backdrop-switch button.on {
  background: rgb(255 255 255 / 22%);
  color: #fff;
  font-weight: 600;
}
.bg-light .backdrop-switch button.on {
  background: #fff;
  color: #0f172a;
}
.stage-canvas {
  min-height: 156px;
  display: grid;
  place-items: center;
  padding: 18px;
}
.preview-widget {
  display: flex;
  align-items: center;
  justify-content: center;
  transition: transform 0.16s ease, background-color 0.16s ease;
}
.preview-widget.skin-card {
  min-width: 214px;
  padding: 14px 22px;
  border-radius: 14px;
  border: 1px solid;
  box-shadow: 0 10px 28px rgb(0 0 0 / 22%);
}
.preview-widget.skin-pomodoro {
  width: 280px;
  padding: 14px 18px;
  border-radius: 15px;
  border: 1px solid;
  box-shadow: 0 10px 28px rgb(0 0 0 / 22%);
}
.widget-inner {
  display: flex;
  flex-direction: column;
  align-items: center;
  width: 100%;
  font-family: 'Segoe UI Variable Display', 'Segoe UI', sans-serif;
  font-variant-numeric: tabular-nums;
}
.mini-h {
  font-size: 44px;
  line-height: 1.02;
  text-shadow: 0 2px 10px rgb(0 0 0 / 50%);
}
.mini-v {
  display: flex;
  flex-direction: column;
  align-items: center;
  font-size: 32px;
  line-height: 0.96;
  text-shadow: 0 2px 10px rgb(0 0 0 / 50%);
}
.mini-v .sep {
  font-size: 16px;
  opacity: 0.7;
  line-height: 0.75;
}
.card-time {
  font-size: 38px;
  line-height: 1.05;
}
.card-sub {
  margin-top: 5px;
  font-size: 12px;
  opacity: 0.72;
}
.pomo-phase {
  font-size: 11px;
  opacity: 0.7;
}
.pomo-digits {
  font-size: 38px;
  line-height: 1.1;
  margin: 2px 0 6px;
}
.pomo-bar {
  width: 84%;
  height: 5px;
  border-radius: 999px;
  background: rgb(148 163 184 / 28%);
  overflow: hidden;
  margin-bottom: 10px;
}
.pomo-bar span {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: #3b82f6;
}
.pomo-btns {
  display: flex;
  gap: 6px;
}
.mock-btn {
  padding: 3px 12px;
  border-radius: 6px;
  border: 1px solid rgb(148 163 184 / 35%);
  font-size: 11px;
}
.mock-btn.primary {
  border-color: transparent;
  background: #3b82f6;
  color: #fff;
  font-weight: 600;
}

.panel {
  display: flex;
  flex-direction: column;
  gap: 11px;
  padding: 15px 17px;
  border-radius: 13px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
}
.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
}
.label {
  font-size: 12.5px;
  color: var(--text);
  flex: none;
}
.segmented {
  display: inline-flex;
  gap: 2px;
  padding: 3px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--border) 45%, transparent);
}
.segmented button {
  padding: 4px 13px;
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
.swatches {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
}
.swatch {
  width: 24px;
  height: 24px;
  border-radius: 50%;
  border: 2px solid var(--border);
  padding: 0;
  cursor: pointer;
  transition: transform 0.12s, border-color 0.12s;
}
.swatch:hover { transform: scale(1.1); }
.swatch.on {
  border-color: var(--primary);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--primary) 30%, transparent);
}
.swatch.auto {
  background: linear-gradient(135deg, #181c24 50%, #f4f6fa 50%);
  color: #3b82f6;
  font-size: 10px;
  font-weight: 700;
  display: grid;
  place-items: center;
}
.swatch.picker {
  width: 26px;
  height: 26px;
  border: 1px dashed var(--border-strong);
  background: transparent;
}
.footer-row {
  padding-top: 10px;
  border-top: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
  align-items: flex-start;
}
.hint {
  margin: 0;
  font-size: 11.5px;
  color: var(--text-muted);
  line-height: 1.5;
  flex: 1;
}
</style>
