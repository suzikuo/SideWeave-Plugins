<script setup lang="ts">
import { ref } from 'vue'
import Button from '@ui-sdk/Button.vue'
import {
  copyText,
  deleteShare,
  pickDirectory,
  pickFiles,
  saveShare,
  type QuickShareInput,
  type QuickShareView,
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

const editing = ref<QuickShareInput | null>(null)
const expiryPreset = ref<'keep' | 'none' | '1h' | '24h' | '7d'>('none')

function randomCode() {
  return Math.random().toString(36).slice(2, 8)
}

async function openAddFile() {
  try {
    const paths = await pickFiles()
    if (!paths.length) return
    const target = paths[0]
    const name = target.split(/[\\/]/).pop() || 'file'
    editing.value = {
      id: '',
      code: randomCode(),
      name,
      target_path: target,
      is_dir: false,
      passcode: '',
      expires_at_ms: null,
      max_downloads: null,
      download_count: 0,
      enabled: true,
      created_at_label: '',
    }
    expiryPreset.value = 'none'
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function openAddDir() {
  try {
    const dir = await pickDirectory('选择要生成直链的文件夹')
    if (!dir) return
    const name = dir.split(/[\\/]/).filter(Boolean).pop() || 'folder'
    editing.value = {
      id: '',
      code: randomCode(),
      name,
      target_path: dir,
      is_dir: true,
      passcode: '',
      expires_at_ms: null,
      max_downloads: null,
      download_count: 0,
      enabled: true,
      created_at_label: '',
    }
    expiryPreset.value = 'none'
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

function openEdit(s: QuickShareView) {
  editing.value = {
    id: s.id,
    code: s.code,
    name: s.name,
    target_path: s.target_path,
    is_dir: s.is_dir,
    passcode: s.passcode,
    expires_at_ms: s.expires_at_ms,
    max_downloads: s.max_downloads,
    download_count: s.download_count,
    enabled: s.enabled,
    created_at_label: s.created_at_label,
  }
  expiryPreset.value = s.expires_at_ms ? 'keep' : 'none'
}

async function submit() {
  if (!editing.value) return
  const draft = { ...editing.value }
  const now = Date.now()
  if (expiryPreset.value === 'none') draft.expires_at_ms = null
  else if (expiryPreset.value === '1h') draft.expires_at_ms = now + 3600_000
  else if (expiryPreset.value === '24h') draft.expires_at_ms = now + 86400_000
  else if (expiryPreset.value === '7d') draft.expires_at_ms = now + 7 * 86400_000

  try {
    const res = await saveShare(draft, props.snapshot.active_room_id)
    editing.value = null
    emit('updated', res.snapshot)
    emit('notify', '快传直链已生成')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function toggleEnabled(s: QuickShareView) {
  try {
    const res = await saveShare(
      {
        id: s.id,
        code: s.code,
        name: s.name,
        target_path: s.target_path,
        is_dir: s.is_dir,
        passcode: s.passcode,
        expires_at_ms: s.expires_at_ms,
        max_downloads: s.max_downloads,
        download_count: s.download_count,
        enabled: !s.enabled,
        created_at_label: s.created_at_label,
      },
      props.snapshot.active_room_id,
    )
    emit('updated', res.snapshot)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function removeShare(s: QuickShareView) {
  try {
    const snap = await deleteShare(s.id, props.snapshot.active_room_id)
    emit('updated', snap)
    emit('notify', `已删除直链：${s.name}`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

function onShareContextMenu(e: MouseEvent, s: QuickShareView) {
  showContextMenu(e, [
    {
      id: 'copy-url',
      label: '复制直链地址',
      icon: 'copy',
      action: () => copyText(s.lan_url).then(() => emit('notify', '直链已复制')),
    },
    {
      id: 'qr',
      label: '显示扫码二维码',
      icon: 'qr',
      action: () =>
        emit(
          'open-qr',
          `快传直链 · ${s.name}`,
          s.lan_url,
          s.has_passcode ? `提取码：${s.passcode}` : '扫码直接下载',
        ),
    },
    { id: 'd1', label: '', divider: true },
    {
      id: 'edit',
      label: '编辑提取码与限制',
      icon: 'edit',
      action: () => openEdit(s),
    },
    {
      id: 'toggle',
      label: s.enabled ? '停用此直链' : '启用此直链',
      icon: 'power',
      action: () => toggleEnabled(s),
    },
    { id: 'd2', label: '', divider: true },
    {
      id: 'del',
      label: '删除直链',
      icon: 'trash',
      danger: true,
      action: () => removeShare(s),
    },
  ])
}
</script>

<template>
  <div class="pane-scroll">
    <div class="section-bar">
      <span class="section-desc">生成独立短链 /s/短码，无需账号即可按提取码或下载次数限制分享文件。</span>
      <div class="head-btns">
        <Button size="sm" @click="openAddFile">分享文件</Button>
        <Button size="sm" variant="outline" @click="openAddDir">分享文件夹</Button>
      </div>
    </div>

    <div v-if="snapshot.shares.length" class="row-list">
      <div
        v-for="s in snapshot.shares"
        :key="s.id"
        class="item-row"
        :class="{ disabled: !s.enabled }"
        @contextmenu="onShareContextMenu($event, s)"
      >
        <div class="row-ico">
          <HubIcon :name="s.is_dir ? 'folder' : 'file'" :size="17" />
        </div>

        <div class="row-main">
          <div class="row-title">
            <strong>{{ s.name }}</strong>
            <span v-if="s.has_passcode" class="tag warn">提取码</span>
            <span class="tag">
              下载 {{ s.download_count }}{{ s.max_downloads ? ` / ${s.max_downloads}` : '' }}
            </span>
            <span v-if="!s.enabled" class="tag danger">已停用</span>
          </div>
          <div class="row-sub mono">{{ s.target_path }}</div>
          <div class="row-sub mono link">{{ s.lan_url }}</div>
        </div>

        <div class="row-actions">
          <button
            type="button"
            class="act-btn"
            title="复制直链"
            @click="copyText(s.lan_url).then(() => emit('notify', '直链已复制'))"
          >
            <HubIcon name="copy" :size="14" />
          </button>
          <button
            type="button"
            class="act-btn"
            title="显示二维码"
            @click="
              emit(
                'open-qr',
                `快传直链 · ${s.name}`,
                s.lan_url,
                s.has_passcode ? `提取码：${s.passcode}` : '扫码直接下载',
              )
            "
          >
            <HubIcon name="qr" :size="14" />
          </button>
          <button type="button" class="act-btn" title="编辑" @click="openEdit(s)">
            <HubIcon name="edit" :size="14" />
          </button>
          <button type="button" class="act-btn" title="更多操作" @click="onShareContextMenu($event, s)">
            <HubIcon name="more" :size="14" />
          </button>
        </div>
      </div>
    </div>

    <div v-else class="empty-state">
      <HubIcon name="link" :size="26" />
      <p>暂无快传直链</p>
      <div class="head-btns">
        <Button size="sm" variant="outline" @click="openAddFile">分享文件</Button>
        <Button size="sm" variant="outline" @click="openAddDir">分享文件夹</Button>
      </div>
    </div>

    <div v-if="editing" class="overlay" @click.self="editing = null">
      <section class="dialog form-dialog">
        <header class="dialog-head">
          <strong>{{ editing.id ? '编辑快传直链' : '创建快传直链' }}</strong>
          <Button variant="ghost" size="icon-sm" @click="editing = null">
            <HubIcon name="x" :size="15" />
          </Button>
        </header>
        <div class="dialog-body form-grid">
          <label>名称</label>
          <input v-model="editing.name" />
          <label>短链代码</label>
          <div class="code-row">
            <span class="prefix">/s/</span>
            <input v-model="editing.code" placeholder="字母或数字，留空自动生成" />
          </div>
          <label>提取码（可选）</label>
          <input v-model="editing.passcode" placeholder="留空则免提取码直接下载" />
          <label>有效期</label>
          <select v-model="expiryPreset">
            <option v-if="editing.expires_at_ms" value="keep">保持当前截止时间</option>
            <option value="none">永久有效</option>
            <option value="1h">1 小时</option>
            <option value="24h">24 小时</option>
            <option value="7d">7 天</option>
          </select>
          <label>最大下载次数</label>
          <input
            type="number"
            min="1"
            :value="editing.max_downloads ?? ''"
            placeholder="留空不限次数"
            @input="
              editing.max_downloads = ($event.target as HTMLInputElement).value
                ? Number(($event.target as HTMLInputElement).value)
                : null
            "
          />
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
.head-btns {
  display: flex;
  gap: 6px;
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
.tag {
  padding: 1px 6px;
  border-radius: 5px;
  font-size: 10.5px;
  font-weight: 500;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-muted);
}
.tag.warn {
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
  width: min(450px, 100%);
}
.form-grid {
  display: grid;
  grid-template-columns: 92px 1fr;
  gap: 10px 12px;
  align-items: center;
  font-size: 12.5px;
}
.form-grid > label {
  color: var(--text-muted);
}
.code-row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.prefix {
  font-family: var(--font-mono);
  color: var(--text-muted);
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
</style>
