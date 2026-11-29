<script setup lang="ts">
import { onMounted, onUnmounted, ref } from 'vue'
import Toast from '../../../ui-sdk/Toast.vue'
import { errorMessage, onPluginLifecycle } from '../../../ui-sdk/runtime'
import {
  copyText,
  getSnapshot,
  onHubUpdated,
  startServer,
  stopServer,
  type SnapshotView,
} from './api'
import CertModal from './components/CertModal.vue'
import ChatPane from './components/ChatPane.vue'
import ContextMenu from './components/ContextMenu.vue'
import FoldersPane from './components/FoldersPane.vue'
import HubIcon from './components/HubIcon.vue'
import QrModal from './components/QrModal.vue'
import SettingsModal from './components/SettingsModal.vue'
import SharesPane from './components/SharesPane.vue'
import UsersPane from './components/UsersPane.vue'
import { closeContextMenu, showContextMenu, showTextEditContextMenu } from './contextMenu'

type MainTab = 'chat' | 'folders' | 'shares' | 'users'

const activeTab = ref<MainTab>('chat')
const activeRoomId = ref('default')
const snapshot = ref<SnapshotView | null>(null)
const busy = ref(false)
const settingsOpen = ref(false)
const certOpen = ref(false)
const pendingPermUsername = ref<string | null>(null)
const qrModal = ref<{ open: boolean; title: string; url: string; subtitle?: string }>({
  open: false,
  title: '',
  url: '',
})

const toast = ref('')
const toastKind = ref<'info' | 'error' | 'success'>('info')

let unlistenEvent: (() => void) | null = null
let unsubLifecycle: (() => void) | null = null
let ws: WebSocket | null = null
let wsReconnectTimer: number | null = null

function notify(message: string, isError = false) {
  toastKind.value = isError ? 'error' : 'success'
  toast.value = ''
  requestAnimationFrame(() => {
    toast.value = message
  })
}

async function refresh(autoStart = false) {
  try {
    const snap = await getSnapshot(activeRoomId.value, autoStart)
    snapshot.value = snap
    activeRoomId.value = snap.active_room_id
    syncWs(snap)
  } catch (e) {
    notify(errorMessage(e), true)
  }
}

function handleSnapshotUpdated(next: SnapshotView) {
  snapshot.value = next
  activeRoomId.value = next.active_room_id
  syncWs(next)
}

async function handleSelectRoom(roomId: string) {
  activeRoomId.value = roomId
  if (ws && ws.readyState === WebSocket.OPEN) {
    try {
      ws.send(JSON.stringify({ type: 'presence', room_id: roomId }))
    } catch {
      // ignore
    }
  }
  await refresh(false)
}

async function handleToggleServer() {
  if (!snapshot.value || busy.value) return
  busy.value = true
  try {
    const snap = snapshot.value.running
      ? await stopServer(activeRoomId.value)
      : await startServer(activeRoomId.value)
    handleSnapshotUpdated(snap)
    notify(snap.running ? `局域网服务已启动：${snap.lan_url}` : '局域网服务已停止')
  } catch (e) {
    notify(errorMessage(e), true)
  } finally {
    busy.value = false
  }
}

function syncWs(snap: SnapshotView) {
  if (!snap.running) {
    closeWs()
    return
  }
  const target = `ws://127.0.0.1:${snap.port}/ws?host=1&room=${encodeURIComponent(activeRoomId.value)}`
  if (
    ws &&
    ws.url.startsWith(`ws://127.0.0.1:${snap.port}/ws?host=1`) &&
    (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)
  ) {
    return
  }
  closeWs()
  try {
    ws = new WebSocket(target)
    ws.onmessage = () => {
      void refresh(false)
    }
    ws.onclose = () => {
      ws = null
      if (snapshot.value?.running) {
        wsReconnectTimer = window.setTimeout(() => {
          if (snapshot.value) syncWs(snapshot.value)
        }, 2500)
      }
    }
  } catch {
    // fallback to plugin event bus
  }
}

function closeWs() {
  if (wsReconnectTimer !== null) {
    window.clearTimeout(wsReconnectTimer)
    wsReconnectTimer = null
  }
  if (ws) {
    try {
      ws.onclose = null
      ws.close()
    } catch {
      // ignore
    }
    ws = null
  }
}

function openConnectQr() {
  if (!snapshot.value) return
  const isAccount = snapshot.value.config.auth_mode === 'account'
  const isHttps = snapshot.value.tls.active
  const baseHint = isAccount
    ? '当前为账号登录模式，扫码打开网页后需输入成员账号与密码登录'
    : snapshot.value.config.access_pin
      ? snapshot.value.config.include_pin_in_qr
        ? '已内含访问码，手机扫码直接进入'
        : '扫码后需输入电脑端设置的访问码'
      : '同一局域网内微信或系统相机扫码即开'
  qrModal.value = {
    open: true,
    title: isHttps ? '手机扫码接入（HTTPS 加密）' : '手机扫码接入局域网互传台',
    url: snapshot.value.qr_connect_url,
    subtitle: isHttps
      ? `${baseHint}；首次访问可点「继续访问」或点击左下角盾牌安装根证书`
      : baseHint,
  }
}

function handleManageUser(username: string) {
  pendingPermUsername.value = username
  activeTab.value = 'users'
}

function handleGlobalContextMenu(e: MouseEvent) {
  // Always suppress native browser/WebView2 right-click menu globally
  e.preventDefault()
  const target = e.target as HTMLElement | null
  if (
    target &&
    (target instanceof HTMLTextAreaElement ||
      (target instanceof HTMLInputElement &&
        !['checkbox', 'radio', 'button', 'submit', 'file'].includes(target.type)))
  ) {
    showTextEditContextMenu(e, target)
    return
  }
  const snap = snapshot.value
  if (!snap) return
  showContextMenu(e, [
    {
      id: 'qr',
      label: '扫码连接',
      icon: 'qr',
      disabled: !snap.running,
      action: () => openConnectQr(),
    },
    {
      id: 'copy-url',
      label: '复制局域网地址',
      icon: 'copy',
      disabled: !snap.running || !snap.lan_url,
      action: () => copyText(snap.lan_url).then(() => notify('局域网地址已复制')),
    },
    { id: 'd1', label: '', divider: true },
    {
      id: 'toggle-srv',
      label: snap.running ? '停止局域网服务' : '启动局域网服务',
      icon: 'power',
      danger: snap.running,
      action: () => handleToggleServer(),
    },
    {
      id: 'cert',
      label: 'HTTPS 证书管理',
      icon: 'shield',
      action: () => {
        certOpen.value = true
      },
    },
    {
      id: 'settings',
      label: '系统设置',
      icon: 'settings',
      action: () => {
        settingsOpen.value = true
      },
    },
    { id: 'd2', label: '', divider: true },
    {
      id: 'refresh',
      label: '刷新状态',
      icon: 'refresh',
      action: () => refresh(false),
    },
  ])
}

function handleEscapeCapture(e: KeyboardEvent) {
  if (e.key !== 'Escape' && e.key !== 'Esc') return
  if (qrModal.value.open) {
    qrModal.value.open = false
    e.preventDefault()
    e.stopImmediatePropagation()
  } else if (certOpen.value) {
    certOpen.value = false
    e.preventDefault()
    e.stopImmediatePropagation()
  } else if (settingsOpen.value) {
    settingsOpen.value = false
    e.preventDefault()
    e.stopImmediatePropagation()
  }
}

onMounted(async () => {
  window.addEventListener('keydown', handleEscapeCapture, true)
  window.addEventListener('contextmenu', handleGlobalContextMenu)
  await refresh(true)
  try {
    unlistenEvent = await onHubUpdated(() => {
      void refresh(false)
    })
  } catch {
    // standalone dev mode
  }
  unsubLifecycle = onPluginLifecycle((active) => {
    if (active && snapshot.value) {
      void refresh(false)
    }
  })
})

onUnmounted(() => {
  window.removeEventListener('keydown', handleEscapeCapture, true)
  window.removeEventListener('contextmenu', handleGlobalContextMenu)
  closeContextMenu()
  closeWs()
  unlistenEvent?.()
  unsubLifecycle?.()
})
</script>

<template>
  <div class="im-shell">
    <!-- 左侧窄导航栏（典型桌面 IM 结构） -->
    <aside class="nav-rail">
      <div class="rail-top">
        <button
          type="button"
          class="rail-status"
          :class="snapshot?.running ? 'on' : 'off'"
          :title="snapshot?.running ? `服务运行中 · ${snapshot.lan_url}` : '服务已停止（点击启动）'"
          :disabled="busy"
          @click="handleToggleServer"
        >
          <span class="rail-dot" />
        </button>

        <nav class="rail-nav">
          <button
            type="button"
            class="rail-btn"
            :class="{ active: activeTab === 'chat' }"
            title="消息频道"
            @click="activeTab = 'chat'"
          >
            <HubIcon name="chat" :size="18" />
          </button>

          <button
            type="button"
            class="rail-btn"
            :class="{ active: activeTab === 'folders' }"
            title="共享文件夹"
            @click="activeTab = 'folders'"
          >
            <HubIcon name="folder" :size="18" />
            <span v-if="snapshot?.mounts.length" class="rail-badge">{{ snapshot.mounts.length }}</span>
          </button>

          <button
            type="button"
            class="rail-btn"
            :class="{ active: activeTab === 'shares' }"
            title="快传直链"
            @click="activeTab = 'shares'"
          >
            <HubIcon name="link" :size="18" />
            <span v-if="snapshot?.shares.length" class="rail-badge">{{ snapshot.shares.length }}</span>
          </button>

          <button
            type="button"
            class="rail-btn"
            :class="{ active: activeTab === 'users' }"
            title="成员与权限"
            @click="activeTab = 'users'"
          >
            <HubIcon name="users" :size="18" />
            <span v-if="snapshot?.users.length" class="rail-badge">{{ snapshot.users.length }}</span>
          </button>
        </nav>
      </div>

      <div class="rail-bottom">
        <button
          type="button"
          class="rail-btn"
          title="手机扫码连接"
          :disabled="!snapshot?.running"
          @click="openConnectQr"
        >
          <HubIcon name="qr" :size="17" />
        </button>

        <button
          v-if="snapshot?.config.https_enabled"
          type="button"
          class="rail-btn"
          :class="{ 'tls-on': snapshot?.tls.active }"
          title="HTTPS 证书管理"
          @click="certOpen = true"
        >
          <HubIcon name="shield" :size="17" />
        </button>

        <button
          type="button"
          class="rail-btn"
          :class="snapshot?.running ? 'srv-on' : 'srv-off'"
          :title="snapshot?.running ? '停止局域网服务' : '启动局域网服务'"
          :disabled="busy"
          @click="handleToggleServer"
        >
          <HubIcon name="power" :size="17" />
        </button>

        <button
          type="button"
          class="rail-btn"
          title="系统设置"
          @click="settingsOpen = true"
        >
          <HubIcon name="settings" :size="17" />
        </button>
      </div>
    </aside>

    <!-- 右侧主工作区 -->
    <main v-if="snapshot" class="im-main">
      <!-- 非聊天标签页的简洁状态顶栏 -->
      <header v-if="activeTab !== 'chat'" class="sub-header">
        <div class="sub-left">
          <span class="sub-title">
            {{
              activeTab === 'folders'
                ? '共享文件夹'
                : activeTab === 'shares'
                  ? '快传直链'
                  : '成员与权限管理'
            }}
          </span>
          <span class="state-chip" :class="snapshot.running ? 'on' : 'off'">
            <span class="chip-dot" />
            {{ snapshot.running ? `运行中 :${snapshot.port}` : '已停止' }}
          </span>
          <button
            v-if="snapshot.running && snapshot.lan_url"
            type="button"
            class="addr-btn"
            title="点击复制局域网地址"
            @click="copyText(snapshot.lan_url).then(() => notify('局域网地址已复制'))"
          >
            {{ snapshot.lan_url }}
          </button>
        </div>

        <div class="sub-right">
          <span v-if="snapshot.config.auth_mode === 'account'" class="meta-tag">账号模式</span>
          <span v-else-if="snapshot.config.access_pin" class="meta-tag warn">访问码</span>
          <span v-if="snapshot.running" class="meta-tag">
            {{ snapshot.external_online_count }} 台外部在线
          </span>
        </div>
      </header>

      <ChatPane
        v-show="activeTab === 'chat'"
        :active="activeTab === 'chat'"
        :snapshot="snapshot"
        :busy="busy"
        @updated="handleSnapshotUpdated"
        @select-room="handleSelectRoom"
        @toggle-server="handleToggleServer"
        @open-cert="certOpen = true"
        @open-connect-qr="openConnectQr"
        @manage-user="handleManageUser"
        @notify="notify"
        @open-qr="(t, u, sub) => (qrModal = { open: true, title: t, url: u, subtitle: sub })"
      />
      <FoldersPane
        v-if="activeTab === 'folders'"
        :snapshot="snapshot"
        @updated="handleSnapshotUpdated"
        @notify="notify"
        @open-qr="(t, u, sub) => (qrModal = { open: true, title: t, url: u, subtitle: sub })"
      />
      <SharesPane
        v-if="activeTab === 'shares'"
        :snapshot="snapshot"
        @updated="handleSnapshotUpdated"
        @notify="notify"
        @open-qr="(t, u, sub) => (qrModal = { open: true, title: t, url: u, subtitle: sub })"
      />
      <UsersPane
        v-if="activeTab === 'users'"
        :snapshot="snapshot"
        :initial-perm-user="pendingPermUsername"
        @consumed-perm-user="pendingPermUsername = null"
        @updated="handleSnapshotUpdated"
        @notify="notify"
      />
    </main>

    <div v-else class="loading-box">正在连接局域网服务…</div>

    <QrModal
      :open="qrModal.open"
      :title="qrModal.title"
      :url="qrModal.url"
      :subtitle="qrModal.subtitle"
      @close="qrModal.open = false"
      @notify="notify"
    />

    <SettingsModal
      v-if="snapshot"
      :open="settingsOpen"
      :snapshot="snapshot"
      @close="settingsOpen = false"
      @updated="handleSnapshotUpdated"
      @notify="notify"
      @open-cert="
        () => {
          settingsOpen = false
          certOpen = true
        }
      "
    />

    <CertModal
      v-if="snapshot"
      :open="certOpen"
      :snapshot="snapshot"
      @close="certOpen = false"
      @updated="handleSnapshotUpdated"
      @notify="notify"
    />

    <ContextMenu />
    <Toast :message="toast" :kind="toastKind" @done="toast = ''" />
  </div>
</template>

<style>
html,
body,
#app {
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  overflow: hidden;
  user-select: none;
}

/* 适配 SideWeave 嵌入详情页 */
html[data-agile-tiles-embedded='true'],
html[data-sideweave_embedded],
html[data-agile-tiles-embedded='true'] body,
html[data-sideweave_embedded] body,
html[data-agile-tiles-embedded='true'] #app,
html[data-sideweave_embedded] #app {
  height: 100% !important;
  min-height: 0 !important;
  padding: 0 !important;
  overflow: hidden !important;
  background: transparent !important;
}

input,
textarea,
code,
.selectable {
  user-select: text;
}
</style>

<style scoped>
.im-shell {
  display: flex;
  width: 100%;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  background: var(--surface);
  color: var(--text);
}
:global(html[data-agile-tiles-embedded='true']) .im-shell,
:global(html[data-sideweave_embedded]) .im-shell {
  background: transparent;
}

/* 左侧图标导航栏 */
.nav-rail {
  width: 50px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: space-between;
  padding: 10px 0;
  background: var(--surface-subtle);
  border-right: 1px solid var(--border);
}
.rail-top,
.rail-bottom,
.rail-nav {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 6px;
  width: 100%;
}
.rail-status {
  width: 28px;
  height: 28px;
  margin-bottom: 6px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface);
  display: grid;
  place-items: center;
  cursor: pointer;
}
.rail-dot {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  background: var(--danger);
}
.rail-status.on .rail-dot {
  background: var(--success);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--success) 25%, transparent);
}
.rail-btn {
  position: relative;
  width: 36px;
  height: 36px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--text-muted);
  display: grid;
  place-items: center;
  cursor: pointer;
  transition: background 0.12s, color 0.12s;
}
.rail-btn:hover:not(:disabled) {
  background: var(--surface-container, var(--surface));
  color: var(--text);
}
.rail-btn:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}
.rail-btn.active {
  background: color-mix(in srgb, var(--primary) 15%, var(--surface));
  color: var(--primary);
}
.rail-btn.active::before {
  content: '';
  position: absolute;
  left: -7px;
  top: 8px;
  bottom: 8px;
  width: 3px;
  border-radius: 0 3px 3px 0;
  background: var(--primary);
}
.rail-btn.tls-on {
  color: var(--success);
}
.rail-btn.srv-on {
  color: var(--success);
}
.rail-btn.srv-off {
  color: var(--danger);
}
.rail-badge {
  position: absolute;
  top: 3px;
  right: 3px;
  min-width: 14px;
  height: 14px;
  padding: 0 3px;
  border-radius: 999px;
  background: var(--surface-container);
  border: 1px solid var(--border);
  color: var(--text-muted);
  font-size: 9.5px;
  font-weight: 700;
  line-height: 12px;
  text-align: center;
}

/* 主区域 */
.im-main {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.sub-header {
  height: 44px;
  padding: 0 14px;
  border-bottom: 1px solid var(--border);
  background: var(--surface);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-shrink: 0;
}
.sub-left,
.sub-right {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.sub-title {
  font-size: 13.5px;
  font-weight: 600;
  white-space: nowrap;
}
.state-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}
.state-chip.on {
  background: rgba(34, 197, 94, 0.14);
  color: var(--success);
}
.state-chip.off {
  background: rgba(239, 68, 68, 0.14);
  color: var(--danger);
}
.chip-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}
.addr-btn {
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 6px;
  max-width: 220px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
}
.addr-btn:hover {
  color: var(--text);
  border-color: var(--border-strong);
}
.meta-tag {
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 6px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-muted);
  white-space: nowrap;
}
.meta-tag.warn {
  color: var(--warning);
}
.loading-box {
  margin: auto;
  color: var(--text-muted);
  font-size: 13px;
}

/* 通用弹窗样式 */
:global(.overlay) {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.52);
  display: grid;
  place-items: center;
  padding: 16px;
  z-index: 60;
}
:global(.dialog) {
  background: var(--surface);
  color: var(--text);
  border: 1px solid var(--border);
  border-radius: 10px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: 0 18px 44px rgba(0, 0, 0, 0.38);
}
:global(.dialog-head) {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 12px 16px;
  border-bottom: 1px solid var(--border);
}
:global(.dialog-head strong) {
  font-size: 13.5px;
}
:global(.dialog-head small) {
  display: block;
  font-size: 11px;
  color: var(--text-muted);
  margin-top: 2px;
}
:global(.dialog-body) {
  padding: 14px 16px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
:global(.dialog-foot) {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 10px 16px;
  border-top: 1px solid var(--border);
}
</style>
