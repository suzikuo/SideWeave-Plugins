<script setup lang="ts">
import { ref, watch } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '@ui-sdk/Icon.vue'
import { copyText, getQrSvg } from '../api'

const props = defineProps<{
  open: boolean
  title: string
  url: string
  subtitle?: string
}>()

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'notify', text: string, isError?: boolean): void
}>()

const svg = ref('')
const loading = ref(false)

watch(
  () => [props.open, props.url] as const,
  async ([isOpen, url]) => {
    if (!isOpen || !url) return
    loading.value = true
    try {
      const res = await getQrSvg(url)
      svg.value = res.svg
    } catch (e: any) {
      emit('notify', String(e?.message || e), true)
    } finally {
      loading.value = false
    }
  },
  { immediate: true },
)

async function handleCopy() {
  try {
    await copyText(props.url)
    emit('notify', '链接已复制到剪贴板')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}
</script>

<template>
  <div v-if="open" class="overlay" @click.self="emit('close')">
    <section class="dialog qr-dialog">
      <header class="dialog-head">
        <div>
          <strong>{{ title }}</strong>
          <small v-if="subtitle">{{ subtitle }}</small>
        </div>
        <Button variant="ghost" size="icon-sm" @click="emit('close')">
          <Icon name="x" :size="16" />
        </Button>
      </header>
      <div class="dialog-body qr-body">
        <div v-if="loading" class="qr-placeholder">正在生成二维码…</div>
        <div v-else class="qr-box" v-html="svg" />
        <code class="qr-url">{{ url }}</code>
      </div>
      <footer class="dialog-foot">
        <Button size="sm" variant="outline" @click="handleCopy">复制链接</Button>
        <Button size="sm" @click="emit('close')">关闭</Button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.qr-dialog {
  width: min(360px, 100%);
}
.qr-body {
  align-items: center;
  text-align: center;
}
.qr-box {
  width: 210px;
  height: 210px;
  padding: 10px;
  border-radius: 12px;
  background: #ffffff;
}
.qr-box :deep(svg) {
  width: 100%;
  height: 100%;
  display: block;
}
.qr-placeholder {
  width: 210px;
  height: 210px;
  display: grid;
  place-items: center;
  color: var(--text-muted);
}
.qr-url {
  width: 100%;
  padding: 7px 10px;
  border-radius: 8px;
  background: var(--bg);
  border: 1px solid var(--border);
  font-family: var(--font-mono);
  font-size: 11.5px;
  word-break: break-all;
}
</style>
