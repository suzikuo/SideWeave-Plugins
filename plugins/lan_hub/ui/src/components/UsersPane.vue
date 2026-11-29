<script setup lang="ts">
import { reactive, ref, watch } from 'vue'
import Button from '@ui-sdk/Button.vue'
import {
  addUser,
  deleteUser,
  kickUser,
  setAuthMode,
  setUserAccess,
  updateUser,
  type AuthMode,
  type FolderMountView,
  type FolderPermission,
  type RoomSummary,
  type SnapshotView,
  type UserView,
} from '../api'
import { showContextMenu } from '../contextMenu'
import HubIcon from './HubIcon.vue'

const props = defineProps<{
  snapshot: SnapshotView
  initialPermUser?: string | null
}>()

const emit = defineEmits<{
  (e: 'updated', snap: SnapshotView): void
  (e: 'notify', text: string, isError?: boolean): void
  (e: 'consumed-perm-user'): void
}>()

const busy = ref(false)
const createForm = reactive({ username: '', display_name: '', password: '' })
const editing = ref<{
  username: string
  display_name: string
  enabled: boolean
  new_password: string
} | null>(null)
const permDialog = ref<{
  username: string
  display_name: string
  roomIds: string[]
  folderPerms: Record<string, FolderPermission>
} | null>(null)

function avatarText(name: string): string {
  return (name || '?').trim().slice(0, 1).toUpperCase()
}

function avatarTone(key: string): string {
  const palette = ['#4f6d9a', '#3b7a6c', '#7c5f99', '#9a6b47', '#4a7c8c', '#8c5468']
  let h = 0
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) | 0
  return palette[Math.abs(h) % palette.length]
}

function userCanSeeRoom(room: RoomSummary, username: string): boolean {
  if (!room.restrict_users) return true
  const low = username.toLowerCase()
  return room.allowed_users.some((u) => u.toLowerCase() === low)
}

function effectiveFolderPerm(mount: FolderMountView, username: string): FolderPermission {
  if (!mount.restrict_users) {
    if (mount.allow_upload) return 'read_write'
    if (mount.allow_read) return 'read'
    return 'none'
  }
  const low = username.toLowerCase()
  const direct = mount.user_permissions[low] ?? mount.user_permissions[username]
  if (direct) return direct
  if (
    Object.keys(mount.user_permissions).length === 0 &&
    mount.allowed_users.some((u) => u.toLowerCase() === low)
  ) {
    return mount.allow_upload ? 'read_write' : mount.allow_read ? 'read' : 'none'
  }
  return 'none'
}

function userAccessSummary(username: string) {
  const visibleRooms = props.snapshot.rooms.filter((r) => userCanSeeRoom(r, username)).length
  let rw = 0
  let ro = 0
  for (const m of props.snapshot.mounts) {
    const p = effectiveFolderPerm(m, username)
    if (p === 'read_write') rw++
    else if (p === 'read') ro++
  }
  return { visibleRooms, totalRooms: props.snapshot.rooms.length, rw, ro }
}

function openPermissions(u: UserView) {
  const roomIds = props.snapshot.rooms
    .filter((r) => userCanSeeRoom(r, u.username))
    .map((r) => r.id)
  const folderPerms: Record<string, FolderPermission> = {}
  for (const m of props.snapshot.mounts) {
    folderPerms[m.id] = effectiveFolderPerm(m, u.username)
  }
  permDialog.value = {
    username: u.username,
    display_name: u.display_name,
    roomIds,
    folderPerms,
  }
}

watch(
  () => props.initialPermUser,
  (uname) => {
    if (!uname) return
    const found = props.snapshot.users.find(
      (u) => u.username.toLowerCase() === uname.toLowerCase(),
    )
    if (found) openPermissions(found)
    emit('consumed-perm-user')
  },
  { immediate: true },
)

function togglePermRoom(roomId: string) {
  if (!permDialog.value) return
  const list = permDialog.value.roomIds
  if (list.includes(roomId)) {
    permDialog.value.roomIds = list.filter((id) => id !== roomId)
  } else {
    permDialog.value.roomIds = [...list, roomId]
  }
}

function setPermFolder(mountId: string, perm: FolderPermission) {
  if (!permDialog.value) return
  permDialog.value.folderPerms = {
    ...permDialog.value.folderPerms,
    [mountId]: perm,
  }
}

async function submitPermissions() {
  if (!permDialog.value) return
  busy.value = true
  try {
    const snap = await setUserAccess({
      username: permDialog.value.username,
      room_ids: permDialog.value.roomIds,
      folder_perms: permDialog.value.folderPerms,
      roomId: props.snapshot.active_room_id,
    })
    const name = permDialog.value.display_name
    permDialog.value = null
    emit('updated', snap)
    emit('notify', `已更新「${name}」的频道与目录权限`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

async function switchAuthMode(mode: AuthMode) {
  if (props.snapshot.config.auth_mode === mode || busy.value) return
  if (mode === 'account' && props.snapshot.users.length === 0) {
    emit('notify', '请先在下方至少创建一个账号，再开启账号登录模式', true)
    return
  }
  busy.value = true
  try {
    const snap = await setAuthMode(mode, props.snapshot.active_room_id)
    emit('updated', snap)
    emit(
      'notify',
      mode === 'account'
        ? '已切换为账号登录模式'
        : '已切换为快捷免账号模式',
    )
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

async function handleCreate() {
  if (!createForm.username.trim() || !createForm.password) {
    emit('notify', '请填写用户名和密码', true)
    return
  }
  busy.value = true
  try {
    const snap = await addUser({
      username: createForm.username.trim(),
      display_name: createForm.display_name.trim(),
      password: createForm.password,
      roomId: props.snapshot.active_room_id,
    })
    createForm.username = ''
    createForm.display_name = ''
    createForm.password = ''
    emit('updated', snap)
    emit('notify', '账号已创建')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

function openEdit(u: UserView) {
  editing.value = {
    username: u.username,
    display_name: u.display_name,
    enabled: u.enabled,
    new_password: '',
  }
}

async function submitEdit() {
  if (!editing.value) return
  busy.value = true
  try {
    const snap = await updateUser({
      username: editing.value.username,
      display_name: editing.value.display_name,
      enabled: editing.value.enabled,
      new_password: editing.value.new_password || undefined,
      roomId: props.snapshot.active_room_id,
    })
    editing.value = null
    emit('updated', snap)
    emit('notify', '用户信息已更新')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    busy.value = false
  }
}

async function toggleEnabled(u: UserView) {
  try {
    const snap = await updateUser({
      username: u.username,
      enabled: !u.enabled,
      roomId: props.snapshot.active_room_id,
    })
    emit('updated', snap)
    emit('notify', u.enabled ? `已停用「${u.username}」并强制下线` : `已启用「${u.username}」`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleKick(u: UserView) {
  try {
    const snap = await kickUser(u.username, props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', `已强制下线 ${u.display_name}`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleDelete(u: UserView) {
  try {
    const snap = await deleteUser(u.username, props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', `已删除账号：${u.username}`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

function onUserContextMenu(e: MouseEvent, u: UserView) {
  showContextMenu(e, [
    {
      id: 'perm',
      label: '配置频道与目录权限',
      icon: 'key',
      action: () => openPermissions(u),
    },
    {
      id: 'edit',
      label: '编辑昵称 / 重置密码',
      icon: 'edit',
      action: () => openEdit(u),
    },
    ...(u.active_sessions > 0
      ? [
          {
            id: 'kick',
            label: '强制踢下线',
            icon: 'logout' as const,
            action: () => handleKick(u),
          },
        ]
      : []),
    {
      id: 'toggle',
      label: u.enabled ? '停用此账号' : '启用此账号',
      icon: 'power',
      action: () => toggleEnabled(u),
    },
    { id: 'd1', label: '', divider: true },
    {
      id: 'del',
      label: '删除账号',
      icon: 'trash',
      danger: true,
      action: () => handleDelete(u),
    },
  ])
}
</script>

<template>
  <div class="pane-scroll">
    <!-- 访问模式切换 -->
    <section class="mode-bar">
      <button
        type="button"
        class="mode-opt"
        :class="{ active: snapshot.config.auth_mode === 'quick' }"
        :disabled="busy"
        @click="switchAuthMode('quick')"
      >
        <div class="mode-head">
          <strong>快捷模式（免账号）</strong>
          <span v-if="snapshot.config.auth_mode === 'quick'" class="state-dot-tag">启用中</span>
        </div>
        <span>扫码直接接入，可选全局访问码，适合个人跨设备互传。</span>
      </button>

      <button
        type="button"
        class="mode-opt"
        :class="{ active: snapshot.config.auth_mode === 'account' }"
        :disabled="busy"
        @click="switchAuthMode('account')"
      >
        <div class="mode-head">
          <strong>账号登录模式（分人权限）</strong>
          <span v-if="snapshot.config.auth_mode === 'account'" class="state-dot-tag">启用中</span>
        </div>
        <span>外部设备需账号密码登录，按成员隔离频道与共享文件夹读写权限。</span>
      </button>
    </section>

    <!-- 添加成员行 -->
    <div class="add-row">
      <input v-model="createForm.username" placeholder="用户名（英文/数字）" maxlength="32" />
      <input v-model="createForm.display_name" placeholder="显示昵称（如：张三）" maxlength="32" />
      <input
        v-model="createForm.password"
        type="password"
        placeholder="登录密码"
        @keyup.enter="handleCreate"
      />
      <Button size="sm" :disabled="busy" @click="handleCreate">
        <HubIcon name="plus" :size="14" /> 添加成员
      </Button>
    </div>

    <!-- 成员列表 -->
    <div v-if="snapshot.users.length" class="row-list">
      <div
        v-for="u in snapshot.users"
        :key="u.username"
        class="item-row"
        :class="{ disabled: !u.enabled }"
        @contextmenu="onUserContextMenu($event, u)"
      >
        <div class="u-avatar" :style="{ background: avatarTone(u.display_name) }">
          {{ avatarText(u.display_name) }}
          <span class="u-dot" :class="{ on: u.active_sessions > 0 }" />
        </div>

        <div class="row-main">
          <div class="row-title">
            <strong>{{ u.display_name }}</strong>
            <span class="mono uname">@{{ u.username }}</span>
            <span v-if="!u.enabled" class="tag danger">已停用</span>
            <span v-else-if="u.active_sessions > 0" class="tag ok">在线 ({{ u.active_sessions }})</span>
            <span v-else class="tag">离线</span>
          </div>
          <div class="row-meta">
            <span class="tag">
              频道 {{ userAccessSummary(u.username).visibleRooms }}/{{ userAccessSummary(u.username).totalRooms }}
            </span>
            <span v-if="snapshot.mounts.length" class="tag">
              目录 {{ userAccessSummary(u.username).rw }} 读写 · {{ userAccessSummary(u.username).ro }} 只读
            </span>
            <span class="sub">创建于 {{ u.created_at_label || '—' }}</span>
          </div>
        </div>

        <div class="row-actions">
          <Button size="xs" variant="outline" @click="openPermissions(u)">权限配置</Button>
          <button type="button" class="act-btn" title="编辑 / 改密" @click="openEdit(u)">
            <HubIcon name="edit" :size="14" />
          </button>
          <button type="button" class="act-btn" title="更多操作" @click="onUserContextMenu($event, u)">
            <HubIcon name="more" :size="14" />
          </button>
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <HubIcon name="users" :size="26" />
      <p>暂未创建成员账号，添加后可开启账号登录模式并按人分权。</p>
    </div>

    <!-- 用户权限配置弹窗 -->
    <div v-if="permDialog" class="overlay" @click.self="permDialog = null">
      <section class="dialog perm-dialog">
        <header class="dialog-head">
          <div>
            <strong>权限配置 · {{ permDialog.display_name }} (@{{ permDialog.username }})</strong>
            <small>与频道页、共享文件夹页实时双向同步</small>
          </div>
          <Button variant="ghost" size="icon-sm" @click="permDialog = null">
            <HubIcon name="x" :size="15" />
          </Button>
        </header>

        <div class="dialog-body perm-dialog-body">
          <div class="perm-section">
            <div class="sec-title">可访问频道</div>
            <div class="room-check-grid">
              <label v-for="r in snapshot.rooms" :key="r.id" class="room-chk">
                <input
                  type="checkbox"
                  :checked="permDialog.roomIds.includes(r.id)"
                  @change="togglePermRoom(r.id)"
                />
                <span>{{ r.name }}</span>
                <span class="mini-tag">{{ r.restrict_users ? '私有' : '公开' }}</span>
              </label>
            </div>
          </div>

          <div class="perm-section">
            <div class="sec-title">共享文件夹权限</div>
            <div v-if="snapshot.mounts.length" class="folder-perm-list">
              <div v-for="m in snapshot.mounts" :key="m.id" class="folder-perm-row">
                <div class="fp-info">
                  <strong>{{ m.name }}</strong>
                  <span class="sub mono">{{ m.root_path }}</span>
                </div>
                <div class="seg">
                  <button
                    type="button"
                    class="seg-btn"
                    :class="{ active: (permDialog.folderPerms[m.id] ?? 'none') === 'none' }"
                    @click="setPermFolder(m.id, 'none')"
                  >
                    无权限
                  </button>
                  <button
                    type="button"
                    class="seg-btn"
                    :class="{ active: permDialog.folderPerms[m.id] === 'read' }"
                    @click="setPermFolder(m.id, 'read')"
                  >
                    只读
                  </button>
                  <button
                    type="button"
                    class="seg-btn rw"
                    :class="{ active: permDialog.folderPerms[m.id] === 'read_write' }"
                    @click="setPermFolder(m.id, 'read_write')"
                  >
                    读写
                  </button>
                </div>
              </div>
            </div>
            <div v-else class="sub">尚未添加共享文件夹。</div>
          </div>

          <small v-if="snapshot.config.auth_mode !== 'account'" class="hint-warn">
            提示：当前为快捷模式，保存后将在切换为「账号登录模式」时自动生效。
          </small>
        </div>

        <footer class="dialog-foot">
          <Button size="sm" variant="outline" @click="permDialog = null">取消</Button>
          <Button size="sm" :disabled="busy" @click="submitPermissions">保存权限</Button>
        </footer>
      </section>
    </div>

    <!-- 编辑用户弹窗 -->
    <div v-if="editing" class="overlay" @click.self="editing = null">
      <section class="dialog user-dialog">
        <header class="dialog-head">
          <strong>编辑账号 · {{ editing.username }}</strong>
          <Button variant="ghost" size="icon-sm" @click="editing = null">
            <HubIcon name="x" :size="15" />
          </Button>
        </header>
        <div class="dialog-body form-grid">
          <label>显示昵称</label>
          <input v-model="editing.display_name" maxlength="32" />
          <label>账号状态</label>
          <label class="chk">
            <input v-model="editing.enabled" type="checkbox" /> 启用（停用将立即断开该用户会话）
          </label>
          <label>重置密码</label>
          <input v-model="editing.new_password" type="password" placeholder="留空表示不修改密码" />
        </div>
        <footer class="dialog-foot">
          <Button size="sm" variant="outline" @click="editing = null">取消</Button>
          <Button size="sm" :disabled="busy" @click="submitEdit">保存</Button>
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
.mode-bar {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 8px;
}
.mode-opt {
  text-align: left;
  padding: 10px 12px;
  border-radius: 9px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  display: flex;
  flex-direction: column;
  gap: 4px;
  cursor: pointer;
}
.mode-opt:hover {
  border-color: var(--border-strong);
}
.mode-opt.active {
  border-color: color-mix(in srgb, var(--primary) 55%, var(--border));
  background: color-mix(in srgb, var(--primary) 7%, var(--surface));
}
.mode-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 12.5px;
}
.mode-opt > span {
  font-size: 11.5px;
  color: var(--text-muted);
  line-height: 1.45;
}
.state-dot-tag {
  font-size: 10.5px;
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(34, 197, 94, 0.15);
  color: var(--success);
  font-weight: 600;
}
.add-row {
  display: flex;
  gap: 7px;
  flex-wrap: wrap;
}
.add-row input {
  flex: 1;
  min-width: 120px;
  padding: 7px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text);
  font-size: 12.5px;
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
  padding: 10px 12px;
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
  opacity: 0.55;
}
.u-avatar {
  position: relative;
  width: 34px;
  height: 34px;
  border-radius: 8px;
  color: #fff;
  font-size: 13px;
  font-weight: 700;
  display: grid;
  place-items: center;
  flex-shrink: 0;
}
.u-dot {
  position: absolute;
  right: -2px;
  bottom: -2px;
  width: 9px;
  height: 9px;
  border-radius: 50%;
  background: var(--text-muted);
  border: 2px solid var(--surface);
}
.u-dot.on {
  background: var(--success);
}
.row-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.row-title,
.row-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.row-title {
  font-size: 13px;
}
.uname {
  font-size: 11.5px;
  color: var(--text-muted);
}
.mono {
  font-family: var(--font-mono);
}
.sub {
  font-size: 11px;
  color: var(--text-muted);
  word-break: break-all;
}
.tag {
  padding: 1px 6px;
  border-radius: 5px;
  font-size: 10.5px;
  font-weight: 500;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-muted);
}
.tag.ok {
  color: var(--success);
  border-color: rgba(34, 197, 94, 0.35);
}
.tag.danger {
  color: var(--danger);
  border-color: rgba(239, 68, 68, 0.35);
}
.row-actions {
  display: flex;
  align-items: center;
  gap: 4px;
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
.perm-dialog {
  width: min(550px, 100%);
  max-height: 88vh;
}
.perm-dialog-body {
  gap: 14px;
}
.perm-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.sec-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text);
}
.room-check-grid {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.room-chk {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 9px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  font-size: 12px;
  cursor: pointer;
}
.mini-tag {
  font-size: 10px;
  color: var(--text-muted);
  padding: 0 5px;
  border-radius: 999px;
  background: var(--surface-container);
}
.folder-perm-list {
  display: flex;
  flex-direction: column;
  gap: 7px;
  max-height: 220px;
  overflow-y: auto;
}
.folder-perm-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  flex-wrap: wrap;
}
.fp-info {
  min-width: 0;
  flex: 1;
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: 12.5px;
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
  background: var(--surface);
  color: var(--text-muted);
  font-size: 11px;
  padding: 4px 9px;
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
  font-size: 11.5px;
  color: var(--warning);
}
.user-dialog {
  width: min(420px, 100%);
}
.form-grid {
  display: grid;
  grid-template-columns: 84px 1fr;
  gap: 10px 12px;
  align-items: center;
  font-size: 12.5px;
}
.form-grid > label {
  color: var(--text-muted);
}
.form-grid input {
  width: 100%;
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
}
</style>
