<script setup lang="ts">
import Button from '@ui-sdk/Button.vue'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import Icon from '../../../ui-sdk/Icon.vue'
import Toast from '../../../ui-sdk/Toast.vue'
import { errorMessage, onPluginLifecycle } from '../../../ui-sdk/runtime'
import {
  activateProfile,
  applyConfig,
  buildShellSnippet,
  clearProxy,
  deleteProfile,
  detectSystemProxy,
  getState,
  saveProfile,
  scanLocalPorts,
  testProxy,
  toggleProxy
} from './api'
import type {
  DetectedLocalProxy,
  ProxyEndpointTestResult,
  ProxyProfile,
  ShellKind,
  StateSnapshot,
  SystemProxyInfo
} from './api'

const DEFAULT_LAN_NO_PROXY =
  'localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,.local'

const snapshot = ref<StateSnapshot | null>(null)
const loading = ref(false)
const busy = ref(false)
const scanning = ref(false)
const testing = ref(false)

const quickMode = ref(true)
const unifiedUrl = ref('http://127.0.0.1:7897')
const httpProxy = ref('http://127.0.0.1:7897')
const httpsProxy = ref('http://127.0.0.1:7897')
const allProxy = ref('http://127.0.0.1:7897')
const noProxy = ref('localhost,127.0.0.1,::1')
const manageNoProxy = ref(true)
const selectedProfileId = ref<string | null>(null)

const detectedPorts = ref<DetectedLocalProxy[]>([])
const testResults = ref<Record<string, ProxyEndpointTestResult>>({})

const shellTab = ref<ShellKind>('powershell')
const shellAction = ref<'apply' | 'clear'>('apply')

const showProfileDialog = ref(false)
const editingProfileId = ref<string | null>(null)
const profileNameInput = ref('')

const confirmDeleteId = ref('')
let confirmDeleteTimer: number | undefined

const toast = ref('')
const toastKind = ref<'info' | 'error' | 'success'>('info')

function showToast(message: string, kind: 'info' | 'error' | 'success' = 'info') {
  toastKind.value = kind
  toast.value = ''
  requestAnimationFrame(() => {
    toast.value = message
  })
}

function hydrateEditor(data: StateSnapshot, forceFromDraft = false) {
  snapshot.value = data
  const source =
    !forceFromDraft && data.enabled && data.status === 'active' ? data.current_env : data.draft

  httpProxy.value = source.http_proxy || data.draft.http_proxy || ''
  httpsProxy.value = source.https_proxy || data.draft.https_proxy || ''
  allProxy.value = source.all_proxy || data.draft.all_proxy || ''
  noProxy.value =
    (data.manage_no_proxy ? source.no_proxy : data.draft.no_proxy) ||
    data.draft.no_proxy ||
    'localhost,127.0.0.1,::1'
  manageNoProxy.value = data.manage_no_proxy
  selectedProfileId.value = data.matched_profile_id ?? data.active_profile_id

  const allSame =
    httpProxy.value.trim() !== '' &&
    httpProxy.value.trim() === httpsProxy.value.trim() &&
    httpProxy.value.trim() === allProxy.value.trim()
  quickMode.value = data.quick_mode && (allSame || (!httpsProxy.value && !allProxy.value))
  unifiedUrl.value = httpProxy.value || httpsProxy.value || allProxy.value || ''
}

function effectiveFormConfig() {
  if (quickMode.value) {
    const url = unifiedUrl.value.trim()
    return {
      http_proxy: url,
      https_proxy: url,
      all_proxy: url,
      no_proxy: noProxy.value.trim()
    }
  }
  return {
    http_proxy: httpProxy.value.trim(),
    https_proxy: httpsProxy.value.trim(),
    all_proxy: allProxy.value.trim(),
    no_proxy: noProxy.value.trim()
  }
}

function switchMode(isQuick: boolean) {
  if (quickMode.value === isQuick) return
  if (isQuick) {
    unifiedUrl.value = httpProxy.value.trim() || httpsProxy.value.trim() || allProxy.value.trim()
  } else {
    const url = unifiedUrl.value.trim()
    if (url) {
      httpProxy.value = url
      httpsProxy.value = url
      allProxy.value = url
    }
  }
  quickMode.value = isQuick
}

async function refresh(silent = false) {
  loading.value = true
  try {
    const data = await getState()
    const firstLoad = snapshot.value === null
    snapshot.value = data
    if (firstLoad) {
      hydrateEditor(data)
    }
  } catch (e) {
    if (!silent) showToast(errorMessage(e), 'error')
  } finally {
    loading.value = false
  }
}

async function handleToggle() {
  if (busy.value) return
  busy.value = true
  try {
    const data = await toggleProxy()
    hydrateEditor(data, !data.enabled)
    showToast(
      data.enabled ? '已写入全局代理环境变量并广播刷新' : '已清除全局代理环境变量（直连）',
      'success'
    )
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

async function handleApply() {
  if (busy.value) return
  const cfg = effectiveFormConfig()
  busy.value = true
  try {
    const data = await applyConfig({
      ...cfg,
      manage_no_proxy: manageNoProxy.value,
      quick_mode: quickMode.value,
      active_profile_id: selectedProfileId.value
    })
    hydrateEditor(data)
    const note = data.last_write?.broadcast_ok
      ? '已写入 HKCU\\Environment 并广播生效（新开终端自动生效）'
      : '已写入 HKCU\\Environment'
    showToast(note, 'success')
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

async function handleClear() {
  if (busy.value) return
  busy.value = true
  try {
    const data = await clearProxy(manageNoProxy.value)
    snapshot.value = data
    showToast('已清除全局代理环境变量', 'success')
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

async function handleSelectProfile(profile: ProxyProfile) {
  if (busy.value) return
  busy.value = true
  try {
    const data = await activateProfile(profile.id)
    hydrateEditor(data)
    testResults.value = {}
    showToast(`已切换并应用预设：${profile.name}`, 'success')
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

function openSaveProfileDialog(existing?: ProxyProfile) {
  if (existing) {
    editingProfileId.value = existing.id
    profileNameInput.value = existing.name
    httpProxy.value = existing.http_proxy
    httpsProxy.value = existing.https_proxy
    allProxy.value = existing.all_proxy
    noProxy.value = existing.no_proxy
    manageNoProxy.value = existing.manage_no_proxy
    const allSame =
      existing.http_proxy !== '' &&
      existing.http_proxy === existing.https_proxy &&
      existing.http_proxy === existing.all_proxy
    quickMode.value = allSame
    unifiedUrl.value = existing.http_proxy || existing.https_proxy || existing.all_proxy
  } else {
    editingProfileId.value = null
    profileNameInput.value = ''
  }
  showProfileDialog.value = true
}

async function confirmSaveProfile() {
  const name = profileNameInput.value.trim()
  if (!name) {
    showToast('请填写预设名称', 'error')
    return
  }
  const cfg = effectiveFormConfig()
  busy.value = true
  try {
    const data = await saveProfile({
      id: editingProfileId.value ?? '',
      name,
      ...cfg,
      manage_no_proxy: manageNoProxy.value
    })
    snapshot.value = data
    showProfileDialog.value = false
    showToast(editingProfileId.value ? `已更新预设：${name}` : `已保存预设：${name}`, 'success')
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

async function handleDeleteProfile(profile: ProxyProfile) {
  if (confirmDeleteId.value !== profile.id) {
    confirmDeleteId.value = profile.id
    window.clearTimeout(confirmDeleteTimer)
    confirmDeleteTimer = window.setTimeout(() => {
      confirmDeleteId.value = ''
    }, 3000)
    return
  }
  window.clearTimeout(confirmDeleteTimer)
  confirmDeleteId.value = ''
  try {
    const data = await deleteProfile(profile.id)
    snapshot.value = data
    showToast(`已删除预设：${profile.name}`, 'success')
  } catch (e) {
    showToast(errorMessage(e), 'error')
  }
}

async function handleImportSystemProxy() {
  try {
    const sys: SystemProxyInfo = await detectSystemProxy()
    if (snapshot.value) {
      snapshot.value = { ...snapshot.value, system_proxy: sys }
    }
    if (!sys.http_proxy && !sys.https_proxy && !sys.all_proxy) {
      showToast('未检测到已配置的 Windows 系统代理地址', 'info')
      return
    }
    httpProxy.value = sys.http_proxy
    httpsProxy.value = sys.https_proxy
    allProxy.value = sys.all_proxy
    if (sys.no_proxy) {
      noProxy.value = sys.no_proxy
      manageNoProxy.value = true
    }
    const allSame =
      sys.http_proxy !== '' &&
      sys.http_proxy === sys.https_proxy &&
      sys.http_proxy === sys.all_proxy
    quickMode.value = allSame
    unifiedUrl.value = sys.http_proxy || sys.https_proxy || sys.all_proxy
    selectedProfileId.value = null
    showToast(
      sys.enabled
        ? '已导入当前 Windows 系统代理，点击「应用并生效」写入环境变量'
        : '系统代理当前未开启，已导入其保存的地址',
      'success'
    )
  } catch (e) {
    showToast(errorMessage(e), 'error')
  }
}

async function handleScanLocalPorts() {
  if (scanning.value) return
  scanning.value = true
  try {
    const found = await scanLocalPorts()
    detectedPorts.value = found
    if (found.length === 0) {
      showToast('未在本机常用代理端口检测到运行中的代理服务', 'info')
    } else {
      showToast(`检测到 ${found.length} 个本地代理端口，点击可直接填入`, 'success')
    }
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    scanning.value = false
  }
}

function applyDetectedPort(item: DetectedLocalProxy) {
  if (item.protocol === 'socks5') {
    quickMode.value = false
    allProxy.value = item.url
    if (!httpProxy.value) httpProxy.value = item.url
    if (!httpsProxy.value) httpsProxy.value = item.url
  } else {
    unifiedUrl.value = item.url
    httpProxy.value = item.url
    httpsProxy.value = item.url
    allProxy.value = item.url
  }
  selectedProfileId.value = null
  showToast(`已填入 ${item.url}（${item.label}）`, 'info')
}

async function handleTestProxy() {
  if (testing.value) return
  const cfg = effectiveFormConfig()
  if (!cfg.http_proxy && !cfg.https_proxy && !cfg.all_proxy) {
    showToast('请先填写至少一个代理地址', 'error')
    return
  }
  testing.value = true
  try {
    const results = await testProxy({
      http_proxy: cfg.http_proxy,
      https_proxy: cfg.https_proxy,
      all_proxy: cfg.all_proxy
    })
    const map: Record<string, ProxyEndpointTestResult> = {}
    for (const r of results) {
      map[r.field] = r
    }
    testResults.value = map
    const failed = results.filter((r) => !r.ok)
    if (failed.length === 0) {
      const firstLatency = results.find((r) => r.latency_ms !== null)?.latency_ms
      showToast(
        firstLatency !== undefined
          ? `代理连通性正常（${firstLatency} ms）`
          : '代理连通性正常',
        'success'
      )
    } else {
      showToast(failed.map((f) => `${f.field}: ${f.message}`).join('\n'), 'error')
    }
  } catch (e) {
    showToast(errorMessage(e), 'error')
  } finally {
    testing.value = false
  }
}

function syncExternalEnvToEditor() {
  if (!snapshot.value) return
  const env = snapshot.value.current_env
  httpProxy.value = env.http_proxy
  httpsProxy.value = env.https_proxy
  allProxy.value = env.all_proxy
  if (env.no_proxy) {
    noProxy.value = env.no_proxy
    manageNoProxy.value = true
  }
  const allSame =
    env.http_proxy !== '' &&
    env.http_proxy === env.https_proxy &&
    env.http_proxy === env.all_proxy
  quickMode.value = allSame
  unifiedUrl.value = env.http_proxy || env.https_proxy || env.all_proxy
  showToast('已将当前注册表环境变量载入编辑器', 'info')
}

function fillDefaultNoProxy() {
  noProxy.value = DEFAULT_LAN_NO_PROXY
  manageNoProxy.value = true
}

const statusMeta = computed(() => {
  const s = snapshot.value?.status ?? 'disabled'
  if (s === 'active') {
    return {
      cls: 'online',
      badge: '已开启',
      title: '全局代理环境变量已生效'
    }
  }
  if (s === 'external') {
    return {
      cls: 'warning',
      badge: '外部修改',
      title: '检测到外部设置的代理环境变量'
    }
  }
  return {
    cls: 'off',
    badge: '已关闭',
    title: '当前为直连状态（未设置代理环境变量）'
  }
})

const currentPrimaryEndpoint = computed(() => {
  const env = snapshot.value?.current_env
  if (!env) return ''
  return env.http_proxy || env.https_proxy || env.all_proxy || ''
})

const liveEnvRows = computed(() => {
  const env = snapshot.value?.current_env
  return [
    { key: 'HTTP_PROXY', value: env?.http_proxy ?? '' },
    { key: 'HTTPS_PROXY', value: env?.https_proxy ?? '' },
    { key: 'ALL_PROXY', value: env?.all_proxy ?? '' },
    { key: 'NO_PROXY', value: env?.no_proxy ?? '' }
  ]
})

const shellSnippet = computed(() =>
  buildShellSnippet(shellTab.value, shellAction.value, effectiveFormConfig(), manageNoProxy.value)
)

async function copyShellSnippet() {
  try {
    await navigator.clipboard.writeText(shellSnippet.value)
    showToast('已复制终端命令，粘贴到已打开的终端即可立刻生效', 'success')
  } catch {
    showToast('复制失败，请手动选中复制', 'error')
  }
}

let unsubLifecycle: (() => void) | undefined

onMounted(() => {
  refresh()
  unsubLifecycle = onPluginLifecycle((active) => {
    if (active && snapshot.value) {
      refresh(true)
    }
  })
})

onBeforeUnmount(() => {
  window.clearTimeout(confirmDeleteTimer)
  unsubLifecycle?.()
})
</script>

<template>
  <div class="proxy-page">
    <!-- 顶部状态卡片 -->
    <section class="hero-card" :class="statusMeta.cls">
      <div class="hero-left">
        <div class="hero-title-row">
          <span class="status-dot" :class="statusMeta.cls"></span>
          <h1 class="hero-title">{{ statusMeta.title }}</h1>
          <span class="status-badge" :class="statusMeta.cls">{{ statusMeta.badge }}</span>
        </div>
        <p class="hero-sub">
          <template v-if="currentPrimaryEndpoint">
            当前主代理：<code class="inline-code">{{ currentPrimaryEndpoint }}</code>
          </template>
          <template v-else>
            写入 <code class="inline-code">HKCU\Environment</code> 并广播刷新，新打开的终端和程序自动生效
          </template>
        </p>
      </div>

      <div class="hero-actions">
        <Button
          variant="outline"
          size="sm"
          class="icon-btn"
          title="重新读取系统环境变量"
          :disabled="loading"
          @click="refresh()"
        >
          <Icon name="refresh" :size="14" />
        </Button>
        <button
          type="button"
          class="power-switch"
          :class="{ on: snapshot?.enabled }"
          :disabled="busy"
          :title="snapshot?.enabled ? '点击关闭并清除代理环境变量' : '点击开启全局代理环境变量'"
          @click="handleToggle"
        >
          <span class="power-thumb"></span>
          <span class="power-label">{{ snapshot?.enabled ? '开启中' : '已关闭' }}</span>
        </button>
      </div>
    </section>

    <!-- 外部修改提示 -->
    <div v-if="snapshot?.status === 'external'" class="notice-banner">
      <Icon name="info" :size="15" />
      <span>当前注册表中的代理值与插件内预设不同，可能由其他工具修改。</span>
      <button type="button" class="link-btn" @click="syncExternalEnvToEditor">载入到编辑器</button>
    </div>

    <!-- 快捷发现与系统代理读取 -->
    <section class="card discovery-bar">
      <div class="discovery-left">
        <Button variant="outline" size="sm" class="btn" @click="handleImportSystemProxy">
          <Icon name="globe" :size="14" /> 读取 Windows 系统代理
        </Button>
        <Button
          variant="outline"
          size="sm"
          class="btn"
          :disabled="scanning"
          @click="handleScanLocalPorts"
        >
          <Icon name="activity" :size="14" /> {{ scanning ? '扫描中…' : '扫描本机代理端口' }}
        </Button>
      </div>
      <div v-if="snapshot?.system_proxy?.raw_server" class="sys-proxy-hint">
        系统代理：
        <span :class="snapshot.system_proxy.enabled ? 'text-ok' : 'text-muted'">
          {{ snapshot.system_proxy.enabled ? '已启用' : '未启用' }}
        </span>
        <code class="inline-code">{{ snapshot.system_proxy.raw_server }}</code>
      </div>
    </section>

    <!-- 扫描结果 -->
    <div v-if="detectedPorts.length > 0" class="detected-strip">
      <span class="strip-label">发现本地端口：</span>
      <button
        v-for="item in detectedPorts"
        :key="item.port"
        type="button"
        class="detected-pill"
        :title="`点击填入 ${item.url}（${item.latency_ms} ms）`"
        @click="applyDetectedPort(item)"
      >
        <span class="pill-proto">{{ item.protocol.toUpperCase() }}</span>
        <span>:{{ item.port }}</span>
        <span class="pill-name">{{ item.label }}</span>
      </button>
    </div>

    <!-- 预设方案 -->
    <section class="card section-block">
      <div class="section-head">
        <span class="section-title">常用预设（点击一键应用）</span>
        <Button variant="outline" size="sm" class="btn sm" @click="openSaveProfileDialog()">
          <Icon name="plus" :size="13" /> 将当前配置存为预设
        </Button>
      </div>
      <div class="preset-grid">
        <div
          v-for="p in snapshot?.profiles ?? []"
          :key="p.id"
          class="preset-chip"
          :class="{ active: snapshot?.matched_profile_id === p.id }"
          @click="handleSelectProfile(p)"
        >
          <div class="preset-main">
            <div class="preset-name">
              <Icon v-if="snapshot?.matched_profile_id === p.id" name="check" :size="13" />
              <span>{{ p.name }}</span>
            </div>
            <div class="preset-url">{{ p.http_proxy || p.https_proxy || p.all_proxy }}</div>
          </div>
          <div class="preset-ops" @click.stop>
            <button
              type="button"
              class="mini-icon"
              title="编辑预设"
              @click="openSaveProfileDialog(p)"
            >
              <Icon name="pencil" :size="12" />
            </button>
            <button
              type="button"
              class="mini-icon danger"
              :class="{ confirming: confirmDeleteId === p.id }"
              :title="confirmDeleteId === p.id ? '再次点击确认删除' : '删除预设'"
              @click="handleDeleteProfile(p)"
            >
              <Icon name="trash" :size="12" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <!-- 代理配置编辑器 -->
    <section class="card section-block">
      <div class="section-head">
        <span class="section-title">环境变量配置</span>
        <div class="segmented">
          <button type="button" :class="{ active: quickMode }" @click="switchMode(true)">
            快捷统一
          </button>
          <button type="button" :class="{ active: !quickMode }" @click="switchMode(false)">
            分项设置
          </button>
        </div>
      </div>

      <div v-if="quickMode" class="form-stack">
        <label class="field">
          <div class="field-label">
            <span>统一代理地址（同步写入 HTTP_PROXY / HTTPS_PROXY / ALL_PROXY）</span>
            <span
              v-if="testResults.HTTP_PROXY"
              class="probe-tag"
              :class="testResults.HTTP_PROXY.ok ? 'ok' : 'err'"
            >
              {{ testResults.HTTP_PROXY.message }}
            </span>
          </div>
          <input
            v-model="unifiedUrl"
            type="text"
            class="mono-input"
            placeholder="例如 http://127.0.0.1:7897 或 socks5://127.0.0.1:10808"
          />
        </label>
      </div>

      <div v-else class="form-stack">
        <label class="field">
          <div class="field-label">
            <span class="env-key">HTTP_PROXY</span>
            <span
              v-if="testResults.HTTP_PROXY"
              class="probe-tag"
              :class="testResults.HTTP_PROXY.ok ? 'ok' : 'err'"
            >
              {{ testResults.HTTP_PROXY.message }}
            </span>
          </div>
          <input
            v-model="httpProxy"
            type="text"
            class="mono-input"
            placeholder="http://127.0.0.1:7897（留空则删除该变量）"
          />
        </label>

        <label class="field">
          <div class="field-label">
            <span class="env-key">HTTPS_PROXY</span>
            <span
              v-if="testResults.HTTPS_PROXY"
              class="probe-tag"
              :class="testResults.HTTPS_PROXY.ok ? 'ok' : 'err'"
            >
              {{ testResults.HTTPS_PROXY.message }}
            </span>
          </div>
          <input
            v-model="httpsProxy"
            type="text"
            class="mono-input"
            placeholder="http://127.0.0.1:7897（留空则删除该变量）"
          />
        </label>

        <label class="field">
          <div class="field-label">
            <span class="env-key">ALL_PROXY</span>
            <span
              v-if="testResults.ALL_PROXY"
              class="probe-tag"
              :class="testResults.ALL_PROXY.ok ? 'ok' : 'err'"
            >
              {{ testResults.ALL_PROXY.message }}
            </span>
          </div>
          <input
            v-model="allProxy"
            type="text"
            class="mono-input"
            placeholder="socks5://127.0.0.1:10808 或 http://127.0.0.1:7897"
          />
        </label>
      </div>

      <!-- NO_PROXY -->
      <div class="no-proxy-box">
        <div class="no-proxy-head">
          <label class="checkbox-label">
            <input v-model="manageNoProxy" type="checkbox" />
            <span>同时管理 <code class="inline-code">NO_PROXY</code>（绕过代理列表）</span>
          </label>
          <button
            v-if="manageNoProxy"
            type="button"
            class="link-btn"
            @click="fillDefaultNoProxy"
          >
            填入常用本地与内网段
          </button>
        </div>
        <input
          v-if="manageNoProxy"
          v-model="noProxy"
          type="text"
          class="mono-input"
          placeholder="localhost,127.0.0.1,::1"
        />
      </div>

      <div class="editor-footer">
        <div class="footer-left">
          <Button
            variant="default"
            size="sm"
            class="btn primary"
            :disabled="busy"
            @click="handleApply"
          >
            <Icon name="check" :size="14" /> 应用并生效
          </Button>
          <Button
            variant="outline"
            size="sm"
            class="btn"
            :disabled="testing"
            @click="handleTestProxy"
          >
            <Icon name="activity" :size="14" /> {{ testing ? '测试中…' : '连通性测试' }}
          </Button>
        </div>
        <Button
          variant="outline"
          size="sm"
          class="btn danger-outline"
          :disabled="busy || !snapshot?.enabled"
          @click="handleClear"
        >
          <Icon name="trash" :size="14" /> 清除全部代理
        </Button>
      </div>
    </section>

    <!-- 底部双栏：当前真实注册表值 + 已打开终端快捷命令 -->
    <div class="bottom-grid">
      <section class="card section-block">
        <div class="section-head">
          <span class="section-title">当前真实环境变量（HKCU\Environment）</span>
        </div>
        <div class="env-table">
          <div v-for="row in liveEnvRows" :key="row.key" class="env-row">
            <span class="env-row-key">{{ row.key }}</span>
            <span v-if="row.value" class="env-row-val" :title="row.value">{{ row.value }}</span>
            <span v-else class="env-row-empty">未设置</span>
          </div>
        </div>
      </section>

      <section class="card section-block">
        <div class="section-head">
          <span class="section-title">已打开终端快捷命令</span>
          <div class="snippet-controls">
            <div class="segmented compact">
              <button
                type="button"
                :class="{ active: shellTab === 'powershell' }"
                @click="shellTab = 'powershell'"
              >
                PS
              </button>
              <button type="button" :class="{ active: shellTab === 'cmd' }" @click="shellTab = 'cmd'">
                CMD
              </button>
              <button
                type="button"
                :class="{ active: shellTab === 'bash' }"
                @click="shellTab = 'bash'"
              >
                Bash
              </button>
            </div>
            <div class="segmented compact">
              <button
                type="button"
                :class="{ active: shellAction === 'apply' }"
                @click="shellAction = 'apply'"
              >
                开启
              </button>
              <button
                type="button"
                :class="{ active: shellAction === 'clear' }"
                @click="shellAction = 'clear'"
              >
                取消
              </button>
            </div>
          </div>
        </div>

        <pre class="snippet-code">{{ shellSnippet }}</pre>

        <div class="snippet-foot">
          <span class="snippet-tip">已打开窗口不继承新注册表，粘贴命令可立即生效</span>
          <Button variant="outline" size="sm" class="btn sm" @click="copyShellSnippet">
            复制命令
          </Button>
        </div>
      </section>
    </div>

    <!-- 保存预设对话框 -->
    <Teleport to="body">
      <div v-if="showProfileDialog" class="mask" @click.self="showProfileDialog = false">
        <div class="dialog">
          <h2>{{ editingProfileId ? '编辑预设' : '保存为新预设' }}</h2>
          <label class="field">
            <span>预设名称 *</span>
            <input
              v-model="profileNameInput"
              type="text"
              placeholder="例如：公司内网代理 / Clash 7897"
              @keyup.enter="confirmSaveProfile"
            />
          </label>
          <div class="dialog-summary">
            <div><span>HTTP_PROXY:</span> {{ effectiveFormConfig().http_proxy || '（空）' }}</div>
            <div><span>HTTPS_PROXY:</span> {{ effectiveFormConfig().https_proxy || '（空）' }}</div>
            <div><span>ALL_PROXY:</span> {{ effectiveFormConfig().all_proxy || '（空）' }}</div>
            <div v-if="manageNoProxy">
              <span>NO_PROXY:</span> {{ effectiveFormConfig().no_proxy || '（空）' }}
            </div>
          </div>
          <footer class="dialog-foot">
            <Button variant="outline" size="sm" class="btn" @click="showProfileDialog = false">
              取消
            </Button>
            <Button
              variant="default"
              size="sm"
              class="btn primary"
              :disabled="busy"
              @click="confirmSaveProfile"
            >
              保存
            </Button>
          </footer>
        </div>
      </div>
    </Teleport>

    <Toast :message="toast" :kind="toastKind" @done="toast = ''" />
  </div>
</template>

<style scoped>
.proxy-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-bottom: 12px;
}

.card {
  border: 1px solid var(--border);
  border-radius: var(--radius-lg, 10px);
  background: var(--surface-subtle);
  padding: 12px 14px;
}

/* 顶部英雄状态条 */
.hero-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 14px 16px;
  border-radius: var(--radius-lg, 10px);
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  transition: border-color 0.2s ease, background 0.2s ease;
}

.hero-card.online {
  border-color: color-mix(in srgb, var(--success) 48%, var(--border));
  background: color-mix(in srgb, var(--success) 7%, var(--surface-subtle));
}

.hero-card.warning {
  border-color: color-mix(in srgb, var(--warning) 52%, var(--border));
  background: color-mix(in srgb, var(--warning) 7%, var(--surface-subtle));
}

.hero-left {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.hero-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.status-dot {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  background: var(--text-muted);
  flex-shrink: 0;
}

.status-dot.online {
  background: var(--success);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 25%, transparent);
}

.status-dot.warning {
  background: var(--warning);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--warning) 25%, transparent);
}

.hero-title {
  margin: 0;
  font-size: 14.5px;
  font-weight: 600;
}

.status-badge {
  padding: 1px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 500;
  background: var(--surface-container);
  color: var(--text-muted);
}

.status-badge.online {
  color: var(--success);
  background: color-mix(in srgb, var(--success) 14%, transparent);
}

.status-badge.warning {
  color: var(--warning);
  background: color-mix(in srgb, var(--warning) 16%, transparent);
}

.hero-sub {
  margin: 0;
  font-size: 12px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.hero-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

/* 总开关 */
.power-switch {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 5px 12px 5px 6px;
  border-radius: 999px;
  border: 1px solid var(--border-strong);
  background: var(--surface-container);
  color: var(--text);
  font-size: 12px;
  font-weight: 600;
  transition: all 0.18s ease;
}

.power-switch .power-thumb {
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: var(--text-muted);
  transition: background 0.18s ease, transform 0.18s ease;
}

.power-switch.on {
  border-color: color-mix(in srgb, var(--success) 65%, transparent);
  background: color-mix(in srgb, var(--success) 20%, var(--surface));
  color: var(--success);
}

.power-switch.on .power-thumb {
  background: var(--success);
}

/* 提示条 */
.notice-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border-radius: var(--radius, 6px);
  border: 1px solid color-mix(in srgb, var(--warning) 45%, var(--border));
  background: color-mix(in srgb, var(--warning) 10%, var(--surface-subtle));
  color: var(--text);
  font-size: 12px;
}

.link-btn {
  margin-left: auto;
  border: none;
  background: transparent;
  color: var(--primary);
  text-decoration: underline;
  font-size: 12px;
  padding: 0;
}

/* 快捷发现栏 */
.discovery-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
  padding: 10px 12px;
}

.discovery-left {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.sys-proxy-hint {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-muted);
}

.text-ok {
  color: var(--success);
  font-weight: 500;
}

.text-muted {
  color: var(--text-muted);
}

.detected-strip {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  padding: 8px 12px;
  border-radius: var(--radius, 6px);
  border: 1px dashed var(--border-strong);
  background: color-mix(in srgb, var(--primary) 4%, var(--surface-subtle));
}

.strip-label {
  font-size: 11.5px;
  color: var(--text-muted);
}

.detected-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 3px 9px;
  border-radius: 999px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 11.5px;
  font-family: var(--font-mono);
}

.detected-pill:hover {
  border-color: var(--primary);
}

.pill-proto {
  font-size: 10px;
  color: var(--success);
  font-weight: 600;
}

.pill-name {
  font-family: var(--font-ui);
  color: var(--text-muted);
  font-size: 11px;
}

/* 分区块 */
.section-block {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}

.section-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text);
}

/* 预设网格 */
.preset-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(200px, 1fr));
  gap: 8px;
}

.preset-chip {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  border-radius: var(--radius, 8px);
  border: 1px solid var(--border);
  background: var(--surface);
  cursor: pointer;
  transition: border-color 0.15s ease, background 0.15s ease;
}

.preset-chip:hover {
  border-color: var(--border-strong);
  background: color-mix(in srgb, var(--primary) 5%, var(--surface));
}

.preset-chip.active {
  border-color: color-mix(in srgb, var(--success) 65%, var(--border));
  background: color-mix(in srgb, var(--success) 9%, var(--surface));
}

.preset-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.preset-name {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 12.5px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preset-url {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.preset-ops {
  display: flex;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
}

.mini-icon {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
}

.mini-icon:hover {
  background: var(--surface-container);
  color: var(--text);
}

.mini-icon.danger:hover {
  color: var(--danger);
}

.mini-icon.confirming {
  background: var(--danger);
  color: #fff;
}

/* 表单 */
.form-stack {
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.field {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.field-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 12px;
  color: var(--text-muted);
}

.env-key {
  font-family: var(--font-mono);
  font-weight: 600;
  color: var(--text);
  font-size: 12px;
}

.probe-tag {
  font-size: 11px;
  padding: 1px 7px;
  border-radius: 999px;
}

.probe-tag.ok {
  color: var(--success);
  background: color-mix(in srgb, var(--success) 13%, transparent);
}

.probe-tag.err {
  color: var(--danger);
  background: color-mix(in srgb, var(--danger) 13%, transparent);
}

input[type='text'] {
  width: 100%;
  padding: 7px 10px;
  border-radius: var(--radius, 6px);
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12.5px;
}

input[type='text']:focus {
  border-color: var(--border-strong);
  outline: none;
}

.mono-input {
  font-family: var(--font-mono);
}

.no-proxy-box {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding-top: 4px;
  border-top: 1px solid color-mix(in srgb, var(--border) 65%, transparent);
}

.no-proxy-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.checkbox-label {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 12px;
  color: var(--text);
  cursor: pointer;
}

.editor-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  padding-top: 4px;
}

.footer-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

/* 按钮与分段器 */
.btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12px;
}

.btn.sm {
  padding: 4px 10px;
  font-size: 11.5px;
}

.btn:hover:not(:disabled) {
  border-color: var(--border-strong);
}

.btn.primary {
  background: var(--primary);
  border-color: var(--primary);
  color: var(--primary-foreground);
}

.btn.danger-outline {
  color: var(--danger);
  border-color: color-mix(in srgb, var(--danger) 42%, var(--border));
}

.btn.danger-outline:hover:not(:disabled) {
  background: color-mix(in srgb, var(--danger) 10%, var(--surface));
}

.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 30px;
  height: 30px;
  padding: 0;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text-muted);
}

.icon-btn:hover {
  color: var(--text);
  border-color: var(--border-strong);
}

.segmented {
  display: inline-flex;
  padding: 2px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface);
}

.segmented button {
  border: none;
  background: transparent;
  color: var(--text-muted);
  padding: 3px 10px;
  border-radius: 5px;
  font-size: 11.5px;
}

.segmented.compact button {
  padding: 2px 7px;
  font-size: 11px;
}

.segmented button.active {
  background: var(--surface-container);
  color: var(--text);
  font-weight: 600;
}

/* 底部双栏 */
.bottom-grid {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
  gap: 12px;
}

.env-table {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.env-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 9px;
  border-radius: 6px;
  background: var(--surface);
  border: 1px solid color-mix(in srgb, var(--border) 65%, transparent);
  font-family: var(--font-mono);
  font-size: 11.5px;
}

.env-row-key {
  font-weight: 600;
  color: var(--text);
  flex-shrink: 0;
}

.env-row-val {
  color: var(--success);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  text-align: right;
}

.env-row-empty {
  color: var(--text-muted);
  opacity: 0.7;
  font-family: var(--font-ui);
  font-size: 11px;
}

.snippet-controls {
  display: flex;
  align-items: center;
  gap: 6px;
}

.snippet-code {
  margin: 0;
  padding: 9px 10px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--surface);
  font-family: var(--font-mono);
  font-size: 11.5px;
  line-height: 1.5;
  overflow-x: auto;
  white-space: pre;
  color: var(--text);
}

.snippet-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.snippet-tip {
  font-size: 11px;
  color: var(--text-muted);
}

.inline-code {
  font-family: var(--font-mono);
  font-size: 11.5px;
  padding: 1px 5px;
  border-radius: 4px;
  background: var(--surface-container);
  color: var(--text);
}

/* 弹窗 */
.mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.48);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 100;
}

.dialog {
  width: min(420px, calc(100vw - 40px));
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px 18px;
  border-radius: var(--radius-lg, 10px);
  border: 1px solid var(--border);
  background: var(--surface);
  box-shadow: var(--shadow);
}

.dialog h2 {
  margin: 0;
  font-size: 14.5px;
  font-weight: 600;
}

.dialog-summary {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 10px;
  border-radius: 6px;
  background: var(--surface-subtle);
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-muted);
  word-break: break-all;
}

.dialog-summary span {
  color: var(--text);
  font-weight: 600;
}

.dialog-foot {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
