<script setup lang="ts">
import { ref, watch } from 'vue'
import Button from '@ui-sdk/Button.vue'
import Icon from '@ui-sdk/Icon.vue'
import {
  pickDirectory,
  pickPemFile,
  refreshInterfaces,
  saveConfig,
  suggestPort,
  type NetworkInterfaceInfo,
  type ServerConfig,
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
  (e: 'open-cert'): void
}>()

const form = ref<ServerConfig>({ ...props.snapshot.config })
const interfaces = ref<NetworkInterfaceInfo[]>([...props.snapshot.interfaces])
const saving = ref(false)

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      form.value = { ...props.snapshot.config }
      interfaces.value = [...props.snapshot.interfaces]
    }
  },
)

function adapterBadge(kind: NetworkInterfaceInfo['kind']) {
  if (kind === 'wifi') return 'Wi-Fi'
  if (kind === 'ethernet') return '以太网'
  if (kind === 'hotspot') return '热点'
  if (kind === 'mesh_vpn') return '组网'
  if (kind === 'virtual') return '虚拟网卡'
  return '其他'
}

async function handleSuggestPort() {
  try {
    form.value.port = await suggestPort()
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleRefreshInterfaces() {
  try {
    interfaces.value = await refreshInterfaces()
    emit('notify', '网卡列表已刷新')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handlePickReceiveDir() {
  try {
    const dir = await pickDirectory('选择聊天接收文件的保存目录')
    if (dir) form.value.receive_dir = dir
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handlePickCert(kind: 'cert' | 'key') {
  try {
    const file = await pickPemFile(kind === 'cert' ? '选择 HTTPS 证书 PEM 文件' : '选择 HTTPS 私钥 PEM 文件')
    if (!file) return
    if (kind === 'cert') form.value.tls_cert_path = file
    else form.value.tls_key_path = file
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleSave() {
  saving.value = true
  try {
    const snap = await saveConfig({ ...form.value }, props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', '设置已保存并生效')
    emit('close')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    saving.value = false
  }
}
</script>

<template>
  <div v-if="open" class="overlay" @click.self="emit('close')">
    <section class="dialog settings-dialog">
      <header class="dialog-head">
        <div>
          <strong>局域网互传设置</strong>
          <small>单端口 HTTP/HTTPS + WS/WSS 自动识别，支持自签与自定义证书</small>
        </div>
        <Button variant="ghost" size="icon-sm" @click="emit('close')">
          <Icon name="x" :size="16" />
        </Button>
      </header>

      <div class="dialog-body form-grid">
        <label>本机显示名称</label>
        <input v-model="form.device_name" placeholder="本机电脑" maxlength="32" />

        <label>监听端口</label>
        <div class="row">
          <input v-model.number="form.port" type="number" min="1024" max="65535" />
          <Button size="xs" variant="outline" @click="handleSuggestPort">自动选空闲端口</Button>
        </div>

        <label>局域网网卡</label>
        <div class="row">
          <select v-model="form.preferred_lan_ip">
            <option value="">自动优选物理网卡（推荐）</option>
            <option v-for="iface in interfaces" :key="iface.ip" :value="iface.ip">
              {{ iface.ip }} · {{ iface.name }} [{{ adapterBadge(iface.kind) }}]{{ iface.recommended ? ' ★' : '' }}
            </option>
          </select>
          <Button size="xs" variant="ghost" @click="handleRefreshInterfaces">
            <Icon name="refresh" :size="14" />
          </Button>
        </div>

        <label>访问验证模式</label>
        <div class="col">
          <select v-model="form.auth_mode">
            <option value="quick">快捷模式（扫码免账号，可选全局访问码）</option>
            <option value="account">账号登录模式（分人账号密码 + 频道/目录权限隔离）</option>
          </select>
          <small class="hint">
            {{
              form.auth_mode === 'account'
                ? '请在「用户管理」标签页维护成员账号，并在频道/共享文件夹中分配可见用户。'
                : '适合个人跨设备随手互传；如需多人隔离，可切换为「账号登录模式」。'
            }}
          </small>
        </div>

        <template v-if="form.auth_mode === 'quick'">
          <label>访问码（可选）</label>
          <div class="col">
            <input v-model="form.access_pin" placeholder="留空表示局域网内免密码直连" maxlength="32" />
            <label class="chk">
              <input v-model="form.include_pin_in_qr" type="checkbox" />
              扫码二维码自动携带访问码（手机扫完直接进，无需手输）
            </label>
          </div>
        </template>

        <label>HTTPS 加密</label>
        <div class="col">
          <div class="row">
            <label class="chk" style="flex: 1">
              <input v-model="form.https_enabled" type="checkbox" />
              启用 HTTPS / WSS 加密传输（同端口自动兼容 HTTP 重定向与证书下载）
            </label>
            <Button v-if="form.https_enabled" size="xs" variant="outline" @click="emit('open-cert')">
              证书管理
            </Button>
          </div>
          <template v-if="form.https_enabled">
            <div class="row">
              <input
                v-model="form.tls_cert_path"
                placeholder="自定义证书 PEM（留空自动生成自签 CA）"
              />
              <Button size="xs" variant="outline" @click="handlePickCert('cert')">选择</Button>
            </div>
            <div class="row">
              <input
                v-model="form.tls_key_path"
                placeholder="自定义私钥 PEM（留空自动生成）"
              />
              <Button size="xs" variant="outline" @click="handlePickCert('key')">选择</Button>
            </div>
          </template>
        </div>

        <label>文件收件目录</label>
        <div class="col">
          <div class="row">
            <input v-model="form.receive_dir" :placeholder="snapshot.effective_receive_dir" />
            <Button size="xs" variant="outline" @click="handlePickReceiveDir">选择</Button>
          </div>
          <small class="hint">手机发来的图片与文件会直接流式保存到此目录</small>
        </div>

        <label>偏好选项</label>
        <div class="col">
          <label class="chk">
            <input v-model="form.auto_start_on_open" type="checkbox" />
            打开插件时自动启动局域网服务
          </label>
          <label class="chk">
            <input v-model="form.notify_on_message" type="checkbox" />
            收到局域网新消息或文件时弹出桌面通知
          </label>
        </div>

        <label>本地数据安全</label>
        <div class="col">
          <span class="hint">
            聊天记录与配置已启用 AES-256-GCM + Windows DPAPI 静态加密（密钥绑定当前系统账户，自动无感加解密）。
          </span>
        </div>
      </div>

      <footer class="dialog-foot">
        <Button size="sm" variant="outline" @click="emit('close')">取消</Button>
        <Button size="sm" :disabled="saving" @click="handleSave">保存设置</Button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.settings-dialog {
  width: min(560px, 100%);
}
.form-grid {
  display: grid;
  grid-template-columns: 108px 1fr;
  gap: 12px;
  align-items: start;
  font-size: 12.5px;
}
.form-grid > label {
  padding-top: 7px;
  color: var(--text-muted);
}
.row {
  display: flex;
  gap: 6px;
  align-items: center;
}
.col {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
input,
select {
  width: 100%;
  flex: 1;
  padding: 7px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font-size: 12.5px;
}
.chk {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  cursor: pointer;
}
.chk input {
  width: auto;
  flex: none;
}
.hint {
  font-size: 11px;
  color: var(--text-muted);
}
</style>
