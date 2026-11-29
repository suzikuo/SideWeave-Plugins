<script setup lang="ts">
import { ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import {
  copyText,
  deleteMount,
  pickDirectory,
  saveMount,
  type FolderMountInput,
  type FolderMountView,
  type FolderPermission,
  type RoomSummary,
  type SnapshotView,
} from '../api'
import { showContextMenu } from '../contextMenu'
import HubIcon from './HubIcon.vue'

const props = defineProps<{
  snapshot: SnapshotView
}>()

const emit = defineEmits<{
  (e: 'updated', snap: SnapshotView): void
  (e: 'notify', text: string, isError?: boolean): void
  (e: 'open-qr', title: string, url: string, subtitle?: string): void
}>()

const editing = ref<FolderMountInput | null>(null)

function defaultPermFor(m: { allow_read: boolean; allow_upload: boolean }): FolderPermission {
  if (m.allow_upload) return 'read_write'
  if (m.allow_read) return 'read'
  return 'none'
}

function getUserPerm(
  m: {
    user_permissions: Record<string, FolderPermission>
    allowed_users: string[]
    allow_read: boolean
    allow_upload: boolean
  },
  username: string,
): FolderPermission {
  const key = username.toLowerCase()
  const direct = m.user_permissions[key] ?? m.user_permissions[username]
  if (direct) return direct
  if (
    Object.keys(m.user_permissions).length === 0 &&
    m.allowed_users.some((u) => u.toLowerCase() === key)
  ) {
    return defaultPermFor(m)
  }
  return 'none'
}

function permSummary(m: FolderMountView): { text: string; tooltip: string } {
  let rw = 0
  let ro = 0
  const lines: string[] = []
  for (const [user, perm] of Object.entries(m.user_permissions)) {
    if (perm === 'read_write') {
      rw++
      lines.push(`${user}: 读写`)
    } else if (perm === 'read') {
      ro++
      lines.push(`${user}: 只读`)
    }
  }
  if (rw === 0 && ro === 0) {
    return { text: '未分配成员', tooltip: '当前没有任何成员被授予访问权限' }
  }
  const parts: string[] = []
  if (rw > 0) parts.push(`${rw} 读写`)
  if (ro > 0) parts.push(`${ro} 只读`)
  return { text: parts.join(' · '), tooltip: lines.join('\n') }
}

async function openAdd() {
  try {
    const dir = await pickDirectory('选择要共享到局域网的文件夹')
    if (!dir) return
    const name = dir.split(/[\\/]/).filter(Boolean).pop() || '共享目录'
    editing.value = {
      id: '',
      name,
      root_path: dir,
      allow_read: true,
      allow_upload: true,
      max_upload_mb: 1024,
      enabled: true,
      restrict_users: false,
      allowed_users: [],
      user_permissions: {},
    }
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

function openEdit(m: FolderMountView, enableRestrict = false) {
  const perms: Record<string, FolderPermission> = {}
  for (const u of props.snapshot.users) {
    const p = m.restrict_users ? getUserPerm(m, u.username) : defaultPermFor(m)
    if (p !== 'none') perms[u.username.toLowerCase()] = p
  }
  editing.value = {
    id: m.id,
    name: m.name,
    root_path: m.root_path,
    allow_read: m.allow_read,
    allow_upload: m.allow_upload,
    max_upload_mb: m.max_upload_mb,
    enabled: m.enabled,
    restrict_users: enableRestrict ? true : m.restrict_users,
    allowed_users: [...m.allowed_users],
    user_permissions: m.restrict_users || enableRestrict ? perms : { ...m.user_permissions },
  }
}

function setEditUserPerm(username: string, perm: FolderPermission) {
  if (!editing.value) return
  const key = username.toLowerCase()
  const next = { ...editing.value.user_permissions }
  if (perm === 'none') delete next[key]
  else next[key] = perm
  editing.value.user_permissions = next
}

function setAllUsersPerm(perm: FolderPermission) {
  if (!editing.value) return
  const next: Record<string, FolderPermission> = {}
  if (perm !== 'none') {
    for (const u of props.snapshot.users) {
      next[u.username.toLowerCase()] = perm
    }
  }
  editing.value.user_permissions = next
}

function grantFromRoom(room: RoomSummary, perm: FolderPermission) {
  if (!editing.value) return
  const next = { ...editing.value.user_permissions }
  const targets = room.restrict_users
    ? room.allowed_users
    : props.snapshot.users.map((u) => u.username)
  for (const u of targets) {
    next[u.toLowerCase()] = perm
  }
  editing.value.user_permissions = next
  emit('notify', `已为频道「${room.name}」成员设为${perm === 'read_write' ? '读写' : '只读'}`)
}

async function browseDir() {
  if (!editing.value) return
  try {
    const dir = await pickDirectory('选择共享文件夹')
    if (dir) editing.value.root_path = dir
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function submit() {
  if (!editing.value) return
  const perms = editing.value.restrict_users ? editing.value.user_permissions : {}
  const payload: FolderMountInput = {
    ...editing.value,
    user_permissions: perms,
    allowed_users: editing.value.restrict_users ? Object.keys(perms) : [],
  }
  try {
    const snap = await saveMount(payload, props.snapshot.active_room_id)
    editing.value = null
    emit('updated', snap)
    emit('notify', '共享文件夹配置已保存')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function toggleEnabled(m: FolderMountView) {
  try {
    const snap = await saveMount(
      {
        id: m.id,
        name: m.name,
        root_path: m.root_path,
        allow_read: m.allow_read,
        allow_upload: m.allow_upload,
        max_upload_mb: m.max_upload_mb,
        enabled: !m.enabled,
        restrict_users: m.restrict_users,
        allowed_users: m.allowed_users,
        user_permissions: m.user_permissions,
      },
      props.snapshot.active_room_id,
    )
    emit('updated', snap)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function removeMount(m: FolderMountView) {
  try {
    const snap = await deleteMount(m.id, props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', `已移除共享文件夹：${m.name}`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

function onFolderContextMenu(e: MouseEvent, m: FolderMountView) {
  showContextMenu(e, [
    {
      id: 'copy-url',
      label: '复制访问链接',
      icon: 'copy',
      action: () => copyText(m.lan_url).then(() => emit('notify', '目录链接已复制')),
    },
    {
      id: 'qr',
      label: '显示扫码二维码',
      icon: 'qr',
      action: () => emit('open-qr', `共享目录 · ${m.name}`, m.lan_url, '手机扫码直达该目录'),
    },
    { id: 'd1', label: '', divider: true },
    {
      id: 'perm',
      label: '成员权限配置',
      icon: 'key',
      action: () => openEdit(m, true),
    },
    {
      id: 'edit',
      label: '编辑目录设置',
      icon: 'edit',
      action: () => openEdit(m, false),
    },
    {
      id: 'toggle',
      label: m.enabled ? '停用此目录' : '启用此目录',
      icon: 'power',
      action: () => toggleEnabled(m),
    },
    { id: 'd2', label: '', divider: true },
    {
      id: 'del',
      label: '移除共享目录',
      icon: 'trash',
      danger: true,
      action: () => removeMount(m),
    },
  ])
}
</script>

<template>
  <div class="pane-scroll">
    <div class="section-bar">
      <div class="section-info">
        <span class="section-desc">挂载本地目录供局域网浏览、打包 ZIP 或上传，支持右键快捷操作与按人分权。</span>
      </div>
      <Button size="sm" @click="openAdd">
        <HubIcon name="plus" :size="14" /> 添加目录
      </Button>
    </div>

    <div v-if="snapshot.mounts.length" class="row-list">
      <div
        v-for="m in snapshot.mounts"
        :key="m.id"
        class="item-row"
        :class="{ disabled: !m.enabled }"
        @contextmenu="onFolderContextMenu($event, m)"
      >
        <div class="row-ico">
          <HubIcon name="folder" :size="17" />
        </div>

        <div class="row-main">
          <div class="row-title">
            <strong>{{ m.name }}</strong>
            <span v-if="m.allow_read" class="tag">可读</span>
            <span v-if="m.allow_upload" class="tag">可传 ≤{{ m.max_upload_mb }}MB</span>
            <span v-if="m.restrict_users" class="tag accent" :title="permSummary(m).tooltip">
              <HubIcon name="lock" :size="10" /> {{ permSummary(m).text }}
            </span>
            <span v-else class="tag muted">全员默认权限</span>
            <span v-if="!m.enabled" class="tag danger">已停用</span>
          </div>
          <div class="row-sub mono">{{ m.root_path }}</div>
          <div class="row-sub mono link">{{ m.lan_url }}</div>
        </div>

        <div class="row-actions">
          <button
            type="button"
            class="act-btn"
            title="复制访问链接"
            @click="copyText(m.lan_url).then(() => emit('notify', '目录链接已复制'))"
          >
            <HubIcon name="copy" :size="14" />
          </button>
          <button
            type="button"
            class="act-btn"
            title="显示二维码"
            @click="emit('open-qr', `共享目录 · ${m.name}`, m.lan_url, '手机扫码直达该目录')"
          >
            <HubIcon name="qr" :size="14" />
          </button>
          <button type="button" class="act-btn" title="成员权限" @click="openEdit(m, true)">
            <HubIcon name="key" :size="14" />
          </button>
          <button type="button" class="act-btn" title="更多操作" @click="onFolderContextMenu($event, m)">
            <HubIcon name="more" :size="14" />
          </button>
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <HubIcon name="folder" :size="26" />
      <p>尚未添加共享文件夹</p>
      <Button size="sm" variant="outline" @click="openAdd">选择本地文件夹</Button>
    </div>

    <!-- 编辑弹窗 -->
    <div v-if="editing" class="overlay" @click.self="editing = null">
      <section class="dialog form-dialog">
        <header class="dialog-head">
          <strong>{{ editing.id ? '编辑共享文件夹与权限' : '添加共享文件夹' }}</strong>
          <Button variant="ghost" size="icon-sm" @click="editing = null">
            <HubIcon name="x" :size="15" />
          </Button>
        </header>
        <div class="dialog-body form-grid">
          <label>显示名称</label>
          <input v-model="editing.name" placeholder="例如：工作资料" />

          <label>本地目录</label>
          <div class="row">
            <input v-model="editing.root_path" />
            <Button size="xs" variant="outline" @click="browseDir">选择</Button>
          </div>

          <label>默认权限</label>
          <div class="checks">
            <label class="chk">
              <input v-model="editing.allow_read" type="checkbox" /> 允许浏览、预览、下载与打包 ZIP
            </label>
            <label class="chk">
              <input v-model="editing.allow_upload" type="checkbox" /> 允许上传文件到此目录（重名自动重命名）
            </label>
          </div>

          <label>上传上限 (MB)</label>
          <input v-model.number="editing.max_upload_mb" type="number" min="1" max="4096" />

          <label>成员权限</label>
          <div class="checks">
            <label class="chk">
              <input v-model="editing.restrict_users" type="checkbox" />
              按成员分别设置「无权限 / 只读 / 读写」（账号登录模式下生效）
            </label>

            <div v-if="editing.restrict_users" class="perm-panel">
              <div v-if="snapshot.users.length" class="batch-bar">
                <span class="batch-label">快捷填充：</span>
                <button type="button" class="mini-btn" @click="setAllUsersPerm('read')">全员只读</button>
                <button type="button" class="mini-btn" @click="setAllUsersPerm('read_write')">全员读写</button>
                <button type="button" class="mini-btn" @click="setAllUsersPerm('none')">清空</button>
              </div>

              <div
                v-if="snapshot.users.length && snapshot.rooms.some((r) => r.restrict_users && r.allowed_users.length)"
                class="batch-bar"
              >
                <span class="batch-label">按频道授权：</span>
                <button
                  v-for="r in snapshot.rooms.filter((r) => r.restrict_users && r.allowed_users.length)"
                  :key="r.id"
                  type="button"
                  class="mini-btn"
                  @click="grantFromRoom(r, 'read_write')"
                >
                  + {{ r.name }} 成员(读写)
                </button>
              </div>

              <div v-if="snapshot.users.length" class="perm-list">
                <div v-for="u in snapshot.users" :key="u.username" class="perm-row">
                  <div class="perm-user">
                    <strong>{{ u.display_name }}</strong>
                    <span class="mono muted-txt">@{{ u.username }}</span>
                  </div>
                  <div class="seg">
                    <button
                      type="button"
                      class="seg-btn"
                      :class="{ active: (editing.user_permissions[u.username.toLowerCase()] ?? 'none') === 'none' }"
                      @click="setEditUserPerm(u.username, 'none')"
                    >
                      无权限
                    </button>
                    <button
                      type="button"
                      class="seg-btn"
                      :class="{ active: editing.user_permissions[u.username.toLowerCase()] === 'read' }"
                      @click="setEditUserPerm(u.username, 'read')"
                    >
                      只读
                    </button>
                    <button
                      type="button"
                      class="seg-btn rw"
                      :class="{ active: editing.user_permissions[u.username.toLowerCase()] === 'read_write' }"
                      @click="setEditUserPerm(u.username, 'read_write')"
                    >
                      读写
                    </button>
                  </div>
                </div>
              </div>
              <div v-else class="muted-txt">
                暂无成员账号，请先在「成员与权限」页创建账号。
              </div>

              <small v-if="snapshot.config.auth_mode !== 'account'" class="hint-warn">
                当前为快捷模式，权限已保存，切换为账号登录模式后自动生效。
              </small>
            </div>
          </div>
        </div>
        <footer class="dialog-foot">
          <Button size="sm" variant="outline" @click="editing = null">取消</Button>
          <Button size="sm" @click="submit">保存</Button>
        </footer>
      </section>
    </div>
  </div>
</template>

<style scoped>
.pane-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.section-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  flex-wrap: wrap;
}
.section-desc {
  font-size: 12px;
  color: var(--text-muted);
}
.row-list {
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border);
  border-radius: 9px;
  overflow: hidden;
  background: var(--surface);
}
.item-row {
  display: flex;
  align-items: center;
  gap: 11px;
  padding: 11px 12px;
  border-bottom: 1px solid var(--border);
  transition: background 0.12s;
}
.item-row:last-child {
  border-bottom: 0;
}
.item-row:hover {
  background: var(--surface-subtle);
}
.item-row.disabled {
  opacity: 0.52;
}
.row-ico {
  width: 34px;
  height: 34px;
  border-radius: 8px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-muted);
  display: grid;
  place-items: center;
  flex-shrink: 0;
}
.row-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.row-title {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  font-size: 13px;
}
.row-sub {
  font-size: 11px;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.row-sub.link {
  color: #60a5fa;
}
.mono {
  font-family: var(--font-mono);
}
.muted-txt {
  font-size: 11.5px;
  color: var(--text-muted);
}
.tag {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 1px 6px;
  border-radius: 5px;
  font-size: 10.5px;
  font-weight: 500;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-muted);
}
.tag.accent {
  color: var(--warning);
  border-color: rgba(245, 158, 11, 0.35);
}
.tag.danger {
  color: var(--danger);
  border-color: rgba(239, 68, 68, 0.35);
}
.row-actions {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}
.act-btn {
  width: 28px;
  height: 28px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  display: grid;
  place-items: center;
  cursor: pointer;
}
.act-btn:hover {
  background: var(--surface-container, var(--surface));
  color: var(--text);
}
.empty-state {
  margin: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
  color: var(--text-muted);
  font-size: 12.5px;
}
.empty-state p {
  margin: 0;
}
.form-dialog {
  width: min(550px, 100%);
  max-height: 90vh;
}
.form-grid {
  display: grid;
  grid-template-columns: 92px 1fr;
  gap: 10px 12px;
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
}
input {
  width: 100%;
  flex: 1;
  padding: 7px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font-size: 12.5px;
}
.checks {
  display: flex;
  flex-direction: column;
  gap: 6px;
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
.perm-panel {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 9px 10px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
}
.batch-bar {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}
.batch-label {
  font-size: 11px;
  color: var(--text-muted);
}
.mini-btn {
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 5px;
  cursor: pointer;
}
.mini-btn:hover {
  border-color: var(--primary);
}
.perm-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  max-height: 185px;
  overflow-y: auto;
}
.perm-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 5px 8px;
  border-radius: 6px;
  background: var(--surface);
  border: 1px solid var(--border);
}
.perm-user {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: 12px;
}
.seg {
  display: inline-flex;
  border: 1px solid var(--border);
  border-radius: 6px;
  overflow: hidden;
  flex-shrink: 0;
}
.seg-btn {
  border: 0;
  background: transparent;
  color: var(--text-muted);
  font-size: 11px;
  padding: 3px 8px;
  cursor: pointer;
}
.seg-btn + .seg-btn {
  border-left: 1px solid var(--border);
}
.seg-btn.active {
  background: var(--primary);
  color: #fff;
  font-weight: 600;
}
.seg-btn.rw.active {
  background: var(--success);
  color: #052e16;
}
.hint-warn {
  font-size: 11px;
  color: var(--warning);
}
</style>
