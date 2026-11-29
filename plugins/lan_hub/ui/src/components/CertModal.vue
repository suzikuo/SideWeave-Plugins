<script setup lang="ts">
import { ref, watch } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '@ui-sdk/Icon.vue'
import {
  copyText,
  getQrSvg,
  openTlsDir,
  regenerateTlsCert,
  trustWindowsCa,
  type SnapshotView,
} from '../api'

const props = defineProps<{
  open: boolean
  snapshot: SnapshotView
}>()

const emit = defineEmits<{
  (e: 'close'): void
  (e: 'updated', snap: SnapshotView): void
  (e: 'notify', text: string, isError?: boolean): void
}>()

const svg = ref('')
const busy = ref(false)
const confirmRegen = ref(false)

watch(
  () => [props.open, props.snapshot.tls.cert_guide_url] as const,
  async ([isOpen, url]) => {
    confirmRegen.value = false
    if (!isOpen || !url) return
    try {
      const res = await getQrSvg(url)
      svg.value = res.svg
    } catch {
      svg.value = ''
    }
  },
  { immediate: true },
)

async function handleTrustWindows() {
  busy.value = true
  try {
    const res = await trustWindowsCa()
    emit('notify', res.message || '根证书已信任')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

async function handleRegenerate() {
  if (!confirmRegen.value) {
    confirmRegen.value = true
    return
  }
  confirmRegen.value = false
  busy.value = true
  try {
    const snap = await regenerateTlsCert(props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', '已重新生成 HTTPS 根证书与服务端证书，服务已自动重载')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

async function handleOpenDir() {
  try {
    await openTlsDir()
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}
</script>

<template>
  <div v-if="open" class="overlay" @click.self="emit('close')">
    <section class="dialog cert-dialog">
      <header class="dialog-head">
        <div>
          <strong>HTTPS 加密与证书管理</strong>
          <small>
            {{
              snapshot.tls.using_custom
                ? '当前使用自定义 PEM 证书'
                : '内置局域网自签 CA，单端口同时兼容 HTTPS/WSS 与 HTTP 证书下载'
            }}
          </small>
        </div>
        <Button variant="ghost" size="icon-sm" @click="emit('close')">
          <Icon name="x" :size="16" />
        </Button>
      </header>

      <div class="dialog-body cert-body">
        <div class="status-row">
          <span class="pill" :class="snapshot.tls.active ? 'ok' : 'off'">
            {{ snapshot.tls.active ? 'HTTPS 已启用运行中' : snapshot.tls.enabled ? '服务未启动' : 'HTTPS 未开启' }}
          </span>
          <span v-if="snapshot.tls.san_ips.length" class="san-text">
            覆盖 IP：{{ snapshot.tls.san_ips.join(' · ') }}
          </span>
        </div>

        <div v-if="snapshot.tls.last_error" class="err-box">
          {{ snapshot.tls.last_error }}
        </div>

        <div v-if="!snapshot.tls.using_custom && snapshot.running" class="qr-row">
          <div v-if="svg" class="qr-box" v-html="svg" />
          <div class="qr-desc">
            <strong>手机扫码安装根证书（可选）</strong>
            <p>
              手机首次访问 HTTPS 地址时可直接点浏览器「继续访问」；若想彻底消除安全提示，扫码打开引导页一键下载并信任根证书即可。
            </p>
            <div class="url-line">
              <code>{{ snapshot.tls.cert_guide_url }}</code>
              <Button
                size="xs"
                variant="outline"
                @click="copyText(snapshot.tls.cert_guide_url).then(() => emit('notify', '证书安装引导地址已复制'))"
              >
                复制
              </Button>
            </div>
          </div>
        </div>

        <div v-if="snapshot.tls.fingerprint_sha256" class="meta-box">
          <div class="meta-label">证书 SHA-256 指纹</div>
          <code class="mono">{{ snapshot.tls.fingerprint_sha256 }}</code>
          <div class="meta-label" style="margin-top: 6px">本地证书路径</div>
          <code class="mono">{{ snapshot.tls.ca_cert_path }}</code>
        </div>
      </div>

      <footer class="dialog-foot cert-foot">
        <div class="foot-left">
          <Button
            v-if="!snapshot.tls.using_custom"
            size="xs"
            variant="outline"
            :disabled="busy"
            @click="handleTrustWindows"
          >
            本机 Windows 一键信任
          </Button>
          <Button size="xs" variant="ghost" @click="handleOpenDir">打开证书目录</Button>
          <Button
            v-if="!snapshot.tls.using_custom"
            size="xs"
            variant="ghost"
            :class="{ warn: confirmRegen }"
            :disabled="busy"
            @click="handleRegenerate"
          >
            {{ confirmRegen ? '再次点击确认重置 CA' : '重新生成证书' }}
          </Button>
        </div>
        <Button size="sm" @click="emit('close')">关闭</Button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.cert-dialog {
  width: min(540px, 100%);
}
.cert-body {
  gap: 12px;
}
.status-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.pill {
  font-size: 11px;
  font-weight: 600;
  padding: 2px 9px;
  border-radius: 999px;
}
.pill.ok {
  background: rgba(34, 197, 94, 0.16);
  color: var(--success);
}
.pill.off {
  background: var(--surface-container);
  color: var(--text-muted);
}
.san-text {
  font-size: 11.5px;
  color: var(--text-muted);
  font-family: var(--font-mono);
}
.err-box {
  padding: 8px 10px;
  border-radius: 8px;
  background: rgba(239, 68, 68, 0.14);
  color: var(--danger);
  font-size: 12px;
}
.qr-row {
  display: flex;
  gap: 14px;
  align-items: center;
  padding: 12px;
  border-radius: 10px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  flex-wrap: wrap;
}
.qr-box {
  width: 132px;
  height: 132px;
  padding: 8px;
  border-radius: 10px;
  background: #fff;
  flex-shrink: 0;
}
.qr-box :deep(svg) {
  width: 100%;
  height: 100%;
  display: block;
}
.qr-desc {
  flex: 1;
  min-width: 200px;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.qr-desc strong {
  font-size: 13px;
}
.qr-desc p {
  margin: 0;
  font-size: 12px;
  color: var(--text-muted);
  line-height: 1.55;
}
.url-line {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 2px;
}
.url-line code {
  flex: 1;
  min-width: 0;
  font-family: var(--font-mono);
  font-size: 11px;
  color: #60a5fa;
  word-break: break-all;
}
.meta-box {
  padding: 10px 12px;
  border-radius: 9px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.meta-label {
  font-size: 11px;
  color: var(--text-muted);
}
.mono {
  font-family: var(--font-mono);
  font-size: 11px;
  word-break: break-all;
  color: var(--text);
}
.cert-foot {
  justify-content: space-between;
  flex-wrap: wrap;
}
.foot-left {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.warn {
  color: var(--warning) !important;
  font-weight: 600;
}
</style>
