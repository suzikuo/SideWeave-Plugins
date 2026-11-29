<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import Button from '@ui-sdk/Button.vue'
import { getCurrentWindow } from '@ui-sdk/runtime'
import {
  clearRoom,
  copyText,
  createRoom,
  deleteMessage,
  deleteRoom,
  getAttachmentChunk,
  getAttachmentDataUrl,
  kickUser,
  openReceiveDir,
  openUrl,
  pasteFromSystemClipboard,
  pickFiles,
  revealAttachment,
  sendLocalFiles,
  sendText,
  updateRoom,
  uploadChunkAbort,
  uploadChunkAppend,
  uploadChunkBegin,
  uploadChunkFinish,
  type ChatMessage,
  type RoomMemberStatus,
  type RoomSummary,
  type SnapshotView,
} from '../api'
import { showContextMenu } from '../contextMenu'
import HubIcon from './HubIcon.vue'

const props = withDefaults(
  defineProps<{
    snapshot: SnapshotView
    active?: boolean
    busy?: boolean
  }>(),
  { active: true, busy: false },
)

const emit = defineEmits<{
  (e: 'updated', snap: SnapshotView): void
  (e: 'select-room', roomId: string): void
  (e: 'toggle-server'): void
  (e: 'open-cert'): void
  (e: 'open-connect-qr'): void
  (e: 'manage-user', username: string): void
  (e: 'notify', text: string, isError?: boolean): void
  (e: 'open-qr', title: string, url: string, subtitle?: string): void
}>()

const feedRef = ref<HTMLElement | null>(null)
const composerInputRef = ref<HTMLTextAreaElement | null>(null)
const draftText = ref('')
const sending = ref(false)
const uploading = ref(false)
const uploadPercent = ref(0)
const isDragging = ref(false)
const lightboxUrl = ref('')
const showMembers = ref(window.innerWidth >= 780)
const imageDataUrls = ref<Record<string, string>>({})
const loadingImageIds = new Set<string>()
const createdBlobUrls: string[] = []

function withTimeout<T>(promise: Promise<T>, ms: number, label: string): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = window.setTimeout(() => {
      reject(new Error(`${label}超时，请重试`))
    }, ms)
    promise.then(
      (val) => {
        window.clearTimeout(timer)
        resolve(val)
      },
      (err) => {
        window.clearTimeout(timer)
        reject(err)
      },
    )
  })
}

function uint8ToBase64(bytes: Uint8Array): string {
  const parts: string[] = []
  const step = 0x2000
  for (let i = 0; i < bytes.length; i += step) {
    parts.push(String.fromCharCode(...bytes.subarray(i, i + step)))
  }
  return btoa(parts.join(''))
}

function base64ToUint8(b64: string): Uint8Array {
  const bin = atob(b64)
  const out = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i)
  return out
}

const roomDialog = ref<{
  open: boolean
  id: string | null
  name: string
  restrictUsers: boolean
  allowed_users: string[]
}>({
  open: false,
  id: null,
  name: '',
  restrictUsers: false,
  allowed_users: [],
})

const activeRoom = computed(
  () => props.snapshot.rooms.find((r) => r.id === props.snapshot.active_room_id) ?? null,
)

const onlineMembers = computed(() =>
  (props.snapshot.room_members ?? []).filter((m) => m.online),
)

const offlineMembers = computed(() =>
  (props.snapshot.room_members ?? []).filter((m) => !m.online),
)

const totalMembers = computed(() => (props.snapshot.room_members ?? []).length)

function avatarText(name: string): string {
  const clean = (name || '?').trim()
  return clean.slice(0, 1).toUpperCase()
}

function avatarTone(key: string): string {
  const palette = ['#4f6d9a', '#3b7a6c', '#7c5f99', '#9a6b47', '#4a7c8c', '#8c5468']
  let h = 0
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) | 0
  return palette[Math.abs(h) % palette.length]
}

function isGroupedWithPrev(index: number): boolean {
  if (index <= 0) return false
  const prev = props.snapshot.messages[index - 1]
  const cur = props.snapshot.messages[index]
  if (!prev || !cur) return false
  if (prev.from_host !== cur.from_host) return false
  if (prev.sender_name !== cur.sender_name) return false
  return Math.abs(cur.created_at_ms - prev.created_at_ms) < 180_000
}

async function loadImagePreview(attId: string) {
  const first = await withTimeout(getAttachmentDataUrl(attId), 12_000, '加载图片')
  if (!first.chunked && first.data_url) {
    imageDataUrls.value = { ...imageDataUrls.value, [attId]: first.data_url }
    return
  }
  if (first.chunked) {
    const parts: BlobPart[] = []
    let offset = 0
    let mime = first.mime || 'image/png'
    for (let guard = 0; guard < 80; guard++) {
      const ch = await withTimeout(
        getAttachmentChunk(attId, offset, 512 * 1024),
        12_000,
        '加载大图分片',
      )
      mime = ch.mime || mime
      if (ch.read > 0 && ch.data_base64) {
        parts.push(base64ToUint8(ch.data_base64))
        offset += ch.read
      }
      if (ch.eof || ch.read === 0) break
    }
    if (parts.length) {
      const url = URL.createObjectURL(new Blob(parts, { type: mime }))
      createdBlobUrls.push(url)
      imageDataUrls.value = { ...imageDataUrls.value, [attId]: url }
    }
  }
}

async function ensureImagePreviews() {
  for (const m of props.snapshot.messages) {
    const att = m.attachment
    if (!att || !att.is_image || !att.local_exists) continue
    if (imageDataUrls.value[att.id] || loadingImageIds.has(att.id)) continue
    loadingImageIds.add(att.id)
    void loadImagePreview(att.id)
      .catch(() => {
        // fallback to file card
      })
      .finally(() => {
        loadingImageIds.delete(att.id)
      })
  }
}

watch(
  () => props.snapshot.messages,
  async () => {
    void ensureImagePreviews()
    await nextTick()
    if (feedRef.value) {
      feedRef.value.scrollTop = feedRef.value.scrollHeight
    }
  },
  { immediate: true, deep: true },
)

function splitLinks(text: string): Array<{ text: string; isLink: boolean }> {
  const re = /(https?:\/\/[^\s]+)/g
  const parts: Array<{ text: string; isLink: boolean }> = []
  let last = 0
  let m: RegExpExecArray | null
  while ((m = re.exec(text)) !== null) {
    if (m.index > last) parts.push({ text: text.slice(last, m.index), isLink: false })
    parts.push({ text: m[0], isLink: true })
    last = m.index + m[0].length
  }
  if (last < text.length) parts.push({ text: text.slice(last), isLink: false })
  return parts
}

function readFileAsBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      const result = String(reader.result || '')
      const idx = result.indexOf(',')
      resolve(idx >= 0 ? result.slice(idx + 1) : result)
    }
    reader.onerror = () => reject(new Error('读取剪贴板或拖入文件失败'))
    reader.readAsDataURL(file)
  })
}

function normalizePastedFilename(file: File): string {
  const raw = (file.name || '').trim()
  if (raw && raw.toLowerCase() !== 'image.png' && raw.toLowerCase() !== 'blob') {
    return raw
  }
  const extMap: Record<string, string> = {
    'image/png': 'png',
    'image/jpeg': 'jpg',
    'image/jpg': 'jpg',
    'image/webp': 'webp',
    'image/gif': 'gif',
    'image/bmp': 'bmp',
    'image/svg+xml': 'svg',
  }
  const ext = extMap[file.type] || 'png'
  const now = new Date()
  const stamp = [
    now.getFullYear(),
    String(now.getMonth() + 1).padStart(2, '0'),
    String(now.getDate()).padStart(2, '0'),
    '_',
    String(now.getHours()).padStart(2, '0'),
    String(now.getMinutes()).padStart(2, '0'),
    String(now.getSeconds()).padStart(2, '0'),
  ].join('')
  return `paste_${stamp}.${ext}`
}

async function handleSendText() {
  const txt = draftText.value.trim()
  if (!txt || sending.value) return
  if (!props.snapshot.running) {
    emit('notify', '服务已停止，请先启动局域网服务后再发送', true)
    return
  }
  sending.value = true
  try {
    const res = await sendText(props.snapshot.active_room_id, txt)
    draftText.value = ''
    emit('updated', res.snapshot)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    sending.value = false
  }
}

async function handlePickFiles() {
  if (!props.snapshot.running) {
    emit('notify', '服务已停止，请先启动局域网服务后再发送文件', true)
    return
  }
  try {
    const paths = await pickFiles()
    if (!paths.length) return
    const snap = await sendLocalFiles(props.snapshot.active_room_id, paths)
    emit('updated', snap)
    emit('notify', `已发送 ${paths.length} 个文件`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function uploadBrowserFiles(files: FileList | File[]) {
  const arr = Array.from(files)
  if (!arr.length) return
  if (!props.snapshot.running) {
    emit('notify', '服务已停止，请先启动局域网服务后再发送图片或文件', true)
    return
  }
  if (uploading.value) return
  uploading.value = true
  uploadPercent.value = 2
  const CHUNK_BYTES = 192 * 1024 // 192 KB raw (~256 KB base64 JSON, far below SideWeave 4 MB dylib ABI limit)
  const totalBytesAll = arr.reduce((acc, f) => acc + Math.max(1, f.size), 0)
  let uploadedBytesAll = 0
  let sentCount = 0
  let latestSnap: SnapshotView | null = null
  try {
    for (const f of arr) {
      if (f.size === 0) {
        emit('notify', `跳过空文件或文件夹：${f.name || '未知项'}`, true)
        continue
      }
      if (f.size > 512 * 1024 * 1024) {
        emit('notify', `文件「${f.name}」超过 512MB，请使用「共享文件夹」分享`, true)
        continue
      }
      const filename = normalizePastedFilename(f)
      const { upload_id } = await withTimeout(
        uploadChunkBegin(props.snapshot.active_room_id, filename),
        10_000,
        '初始化传输',
      )
      try {
        let offset = 0
        while (offset < f.size) {
          const end = Math.min(f.size, offset + CHUNK_BYTES)
          const buf = await withTimeout(f.slice(offset, end).arrayBuffer(), 10_000, '读取本地文件')
          const b64 = uint8ToBase64(new Uint8Array(buf))
          await withTimeout(uploadChunkAppend(upload_id, b64), 12_000, '写入文件分片')
          uploadedBytesAll += end - offset
          offset = end
          uploadPercent.value = Math.min(96, Math.max(4, Math.round((uploadedBytesAll / totalBytesAll) * 96)))
        }
        const res = await withTimeout(
          uploadChunkFinish(upload_id, props.snapshot.active_room_id, ''),
          12_000,
          '完成保存',
        )
        latestSnap = res.snapshot
        sentCount++
      } catch (innerErr) {
        void uploadChunkAbort(upload_id).catch(() => {})
        throw innerErr
      }
    }
    uploadPercent.value = 100
    if (latestSnap) emit('updated', latestSnap)
    if (sentCount > 0) emit('notify', `已发送 ${sentCount} 个图片/文件`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    uploading.value = false
    uploadPercent.value = 0
  }
}

async function handlePasteSystemClipboard(silentIfEmpty = false) {
  if (!props.snapshot.running) {
    emit('notify', '服务已停止，请先启动局域网服务后再发送图片或文件', true)
    return
  }
  if (uploading.value) return
  uploading.value = true
  uploadPercent.value = 35
  try {
    const res = await withTimeout(
      pasteFromSystemClipboard(props.snapshot.active_room_id),
      15_000,
      '读取系统剪贴板',
    )
    if (res.kind !== 'none' && res.snapshot) {
      uploadPercent.value = 100
      emit('updated', res.snapshot)
      emit(
        'notify',
        res.kind === 'image' ? '已发送剪贴板图片' : `已从剪贴板发送 ${res.count} 个文件`,
      )
    } else if (!silentIfEmpty) {
      emit('notify', '系统剪贴板中没有图片或文件', true)
    }
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    uploading.value = false
    uploadPercent.value = 0
  }
}

let lastDropAt = 0

async function handleSendDroppedPaths(paths: string[]) {
  const now = Date.now()
  if (now - lastDropAt < 400) return
  lastDropAt = now
  const clean = paths.filter((p) => typeof p === 'string' && p.trim().length > 0)
  if (!clean.length) return
  if (!props.snapshot.running) {
    emit('notify', '服务已停止，请先启动局域网服务后再发送文件', true)
    return
  }
  if (uploading.value) return
  uploading.value = true
  uploadPercent.value = 40
  try {
    const snap = await withTimeout(
      sendLocalFiles(props.snapshot.active_room_id, clean),
      15_000,
      '发送拖入文件',
    )
    uploadPercent.value = 100
    emit('updated', snap)
    emit('notify', `已发送 ${clean.length} 个拖入文件`)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  } finally {
    uploading.value = false
    uploadPercent.value = 0
  }
}

function extractClipboardFiles(e: ClipboardEvent): File[] {
  const cd = e.clipboardData
  if (!cd) return []
  const files: File[] = []
  if (cd.items) {
    for (const item of Array.from(cd.items)) {
      if (item.kind === 'file') {
        const f = item.getAsFile()
        if (f) files.push(f)
      }
    }
  }
  if (!files.length && cd.files?.length) {
    for (const f of Array.from(cd.files)) files.push(f)
  }
  return files
}

function extractDataTransferFiles(dt: DataTransfer | null): File[] {
  if (!dt) return []
  const files: File[] = []
  if (dt.files?.length) {
    for (const f of Array.from(dt.files)) files.push(f)
  }
  if (!files.length && dt.items?.length) {
    for (const item of Array.from(dt.items)) {
      if (item.kind === 'file') {
        const f = item.getAsFile()
        if (f) files.push(f)
      }
    }
  }
  return files
}

function handlePaste(e: ClipboardEvent) {
  if (!props.active || roomDialog.value.open) return
  const files = extractClipboardFiles(e)
  if (files.length) {
    e.preventDefault()
    e.stopPropagation()
    void uploadBrowserFiles(files)
    return
  }
  const plainText = e.clipboardData?.getData('text/plain') || ''
  if (!plainText.trim()) {
    // WebView2 iframe often hides CF_HDROP / CF_DIB clipboard data; read natively via Windows clipboard RPC
    e.preventDefault()
    e.stopPropagation()
    void handlePasteSystemClipboard(true)
  }
}

function handleCtrlVKeydown(e: KeyboardEvent) {
  if (!props.active || roomDialog.value.open || lightboxUrl.value) return
  if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return
  if (e.key.toLowerCase() !== 'v') return
  const activeEl = document.activeElement
  const isEditable =
    activeEl instanceof HTMLTextAreaElement ||
    (activeEl instanceof HTMLInputElement &&
      !['checkbox', 'radio', 'button', 'submit', 'file'].includes(activeEl.type))
  if (!isEditable) {
    e.preventDefault()
    void handlePasteSystemClipboard(false)
  }
}

let dragDepth = 0
let unlistenTauriDrag: (() => void) | null = null

function handleWindowDragEnter(e: DragEvent) {
  if (!props.active) return
  e.preventDefault()
  dragDepth++
  isDragging.value = true
}

function handleWindowDragOver(e: DragEvent) {
  if (!props.active) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'
  isDragging.value = true
}

function handleWindowDragLeave(e: DragEvent) {
  if (!props.active) return
  e.preventDefault()
  dragDepth = Math.max(0, dragDepth - 1)
  if (dragDepth === 0) isDragging.value = false
}

function handleWindowDrop(e: DragEvent) {
  if (!props.active) return
  e.preventDefault()
  dragDepth = 0
  isDragging.value = false
  const now = Date.now()
  if (now - lastDropAt < 400) return
  const files = extractDataTransferFiles(e.dataTransfer)
  if (files.length) {
    lastDropAt = now
    void uploadBrowserFiles(files)
  }
}

function handleHostDropMessage(event: MessageEvent) {
  if (!props.active) return
  const data = event.data as {
    __agileTiles?: boolean
    type?: string
    paths?: unknown
    payload?: { paths?: unknown }
  } | null
  if (!data || data.__agileTiles !== true) return
  if (data.type === 'drag-enter' || data.type === 'drag-over') {
    isDragging.value = true
  } else if (data.type === 'drag-leave') {
    isDragging.value = false
  } else if (data.type === 'drag-drop' || data.type === 'file-drop') {
    isDragging.value = false
    const raw = Array.isArray(data.paths)
      ? data.paths
      : Array.isArray(data.payload?.paths)
        ? data.payload?.paths
        : []
    const paths = raw.filter((p): p is string => typeof p === 'string')
    if (paths.length) void handleSendDroppedPaths(paths)
  }
}

function openCreateRoom() {
  roomDialog.value = {
    open: true,
    id: null,
    name: '',
    restrictUsers: false,
    allowed_users: [],
  }
}

function openEditRoom(room: RoomSummary) {
  roomDialog.value = {
    open: true,
    id: room.id,
    name: room.name,
    restrictUsers: room.restrict_users,
    allowed_users: [...room.allowed_users],
  }
}

function toggleRoomUser(username: string) {
  const list = roomDialog.value.allowed_users
  if (list.includes(username)) {
    roomDialog.value.allowed_users = list.filter((u) => u !== username)
  } else {
    roomDialog.value.allowed_users = [...list, username]
  }
}

async function submitRoomDialog() {
  const name = roomDialog.value.name.trim()
  if (!name) {
    emit('notify', '请填写频道名称', true)
    return
  }
  const restrict = roomDialog.value.restrictUsers
  const allowed = restrict ? roomDialog.value.allowed_users : []
  try {
    if (roomDialog.value.id) {
      const snap = await updateRoom(roomDialog.value.id, name, allowed, restrict)
      emit('updated', snap)
      emit('notify', '频道设置已更新')
    } else {
      const res = await createRoom(name, allowed, restrict)
      emit('updated', res.snapshot)
      emit('select-room', res.room.id)
      emit('notify', `已创建频道：${res.room.name}`)
    }
    roomDialog.value.open = false
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleDeleteRoom(id: string) {
  try {
    const snap = await deleteRoom(id)
    emit('updated', snap)
    emit('select-room', snap.active_room_id)
    emit('notify', '频道已删除')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleDeleteMessage(m: ChatMessage) {
  try {
    const snap = await deleteMessage(m.id, props.snapshot.active_room_id)
    emit('updated', snap)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleClearRoom(roomId = props.snapshot.active_room_id) {
  try {
    const snap = await clearRoom(roomId)
    emit('updated', snap)
    emit('notify', '已清空频道记录')
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleReveal(attId: string) {
  try {
    await revealAttachment(attId)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleOpenReceiveDir() {
  try {
    await openReceiveDir()
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

async function handleOpenLink(url: string) {
  try {
    await openUrl(url)
  } catch (e: any) {
    emit('notify', String(e?.message || e), true)
  }
}

// ---------------- Custom Context Menus ----------------

function onRoomContextMenu(e: MouseEvent, room: RoomSummary) {
  showContextMenu(e, [
    {
      id: 'edit-room',
      label: '频道名称与权限',
      icon: 'edit',
      action: () => openEditRoom(room),
    },
    {
      id: 'clear-room',
      label: '清空此频道消息',
      icon: 'trash',
      action: () => handleClearRoom(room.id),
    },
    ...(room.is_default
      ? []
      : [
          { id: 'd1', label: '', divider: true },
          {
            id: 'del-room',
            label: '删除频道',
            icon: 'trash' as const,
            danger: true,
            action: () => handleDeleteRoom(room.id),
          },
        ]),
  ])
}

function onMessageContextMenu(e: MouseEvent, m: ChatMessage) {
  const items = []
  if (m.text) {
    items.push({
      id: 'copy-text',
      label: '复制文字',
      icon: 'copy' as const,
      action: () => copyText(m.text).then(() => emit('notify', '文字已复制')),
    })
  }
  if (m.attachment) {
    const att = m.attachment
    items.push({
      id: 'copy-fname',
      label: '复制文件名',
      icon: 'copy' as const,
      action: () => copyText(att.filename).then(() => emit('notify', '文件名已复制')),
    })
    if (att.local_exists) {
      items.push({
        id: 'reveal',
        label: '在资源管理器中定位',
        icon: 'folder-open' as const,
        action: () => handleReveal(att.id),
      })
    }
  }
  if (items.length) items.push({ id: 'div', label: '', divider: true })
  items.push({
    id: 'del-msg',
    label: '删除消息',
    icon: 'trash' as const,
    danger: true,
    action: () => handleDeleteMessage(m),
  })
  showContextMenu(e, items)
}

function onFeedContextMenu(e: MouseEvent) {
  showContextMenu(e, [
    {
      id: 'paste-media',
      label: '粘贴剪贴板图片 / 文件',
      icon: 'clipboard',
      disabled: !props.snapshot.running,
      action: () => handlePasteSystemClipboard(false),
    },
    {
      id: 'send-file',
      label: '发送本地文件…',
      icon: 'paperclip',
      disabled: !props.snapshot.running,
      action: () => handlePickFiles(),
    },
    {
      id: 'open-recv',
      label: '打开收件目录',
      icon: 'folder-open',
      action: () => handleOpenReceiveDir(),
    },
    {
      id: 'qr',
      label: '手机扫码接入',
      icon: 'qr',
      disabled: !props.snapshot.running,
      action: () => emit('open-connect-qr'),
    },
    { id: 'div', label: '', divider: true },
    ...(activeRoom.value
      ? [
          {
            id: 'room-perm',
            label: '频道权限设置',
            icon: 'lock' as const,
            action: () => activeRoom.value && openEditRoom(activeRoom.value),
          },
          {
            id: 'clear',
            label: '清空当前频道消息',
            icon: 'trash' as const,
            danger: true,
            action: () => handleClearRoom(),
          },
        ]
      : []),
  ])
}

function onMemberContextMenu(e: MouseEvent, mb: RoomMemberStatus) {
  const items = []
  if (mb.ips.length) {
    items.push({
      id: 'copy-ip',
      label: `复制 IP (${mb.ips[0]})`,
      icon: 'copy' as const,
      action: () => copyText(mb.ips[0]).then(() => emit('notify', 'IP 已复制')),
    })
  }
  if (mb.username) {
    const uname = mb.username
    items.push({
      id: 'perm',
      label: '管理该成员权限',
      icon: 'key' as const,
      action: () => emit('manage-user', uname),
    })
    if (mb.online) {
      items.push({ id: 'div', label: '', divider: true })
      items.push({
        id: 'kick',
        label: '强制下线',
        icon: 'logout' as const,
        danger: true,
        action: async () => {
          try {
            const snap = await kickUser(uname, props.snapshot.active_room_id)
            emit('updated', snap)
            emit('notify', `已强制下线 ${mb.display_name}`)
          } catch (err: any) {
            emit('notify', String(err?.message || err), true)
          }
        },
      })
    }
  }
  if (!items.length) return
  showContextMenu(e, items)
}

function onComposerContextMenu(e: MouseEvent) {
  const el = composerInputRef.value
  if (!el) return
  const hasSelection = (el.selectionStart ?? 0) !== (el.selectionEnd ?? 0)
  const isReadonly = el.readOnly || el.disabled
  const selectedText = hasSelection
    ? el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0)
    : ''
  showContextMenu(e, [
    {
      id: 'paste-media',
      label: '粘贴图片 / 文件并发送',
      icon: 'clipboard',
      disabled: !props.snapshot.running,
      action: () => handlePasteSystemClipboard(false),
    },
    { id: 'd0', label: '', divider: true },
    {
      id: 'cut',
      label: '剪切文字',
      icon: 'scissors',
      disabled: !hasSelection || isReadonly,
      action: async () => {
        if (!selectedText) return
        try {
          await copyText(selectedText)
        } catch {
          document.execCommand('cut')
          return
        }
        const start = el.selectionStart ?? 0
        const end = el.selectionEnd ?? 0
        draftText.value = el.value.slice(0, start) + el.value.slice(end)
      },
    },
    {
      id: 'copy',
      label: '复制文字',
      icon: 'copy',
      disabled: !hasSelection,
      action: () => copyText(selectedText),
    },
    {
      id: 'paste-text',
      label: '粘贴文字',
      icon: 'clipboard',
      disabled: isReadonly,
      action: async () => {
        try {
          const text = await navigator.clipboard.readText()
          if (text) {
            const start = el.selectionStart ?? el.value.length
            const end = el.selectionEnd ?? el.value.length
            draftText.value = el.value.slice(0, start) + text + el.value.slice(end)
            return
          }
        } catch {
          // fallback below
        }
        await handlePasteSystemClipboard(false)
      },
    },
    {
      id: 'select-all',
      label: '全选',
      icon: 'check',
      disabled: !el.value.length,
      action: () => {
        el.focus()
        el.select()
      },
    },
  ])
}

function handleEscapeLightbox(e: KeyboardEvent) {
  if ((e.key === 'Escape' || e.key === 'Esc') && (lightboxUrl.value || roomDialog.value.open)) {
    if (lightboxUrl.value) lightboxUrl.value = ''
    else if (roomDialog.value.open) roomDialog.value.open = false
    e.preventDefault()
    e.stopImmediatePropagation()
  }
}

onMounted(async () => {
  window.addEventListener('paste', handlePaste, true)
  window.addEventListener('keydown', handleCtrlVKeydown, true)
  window.addEventListener('keydown', handleEscapeLightbox, true)
  window.addEventListener('dragenter', handleWindowDragEnter)
  window.addEventListener('dragover', handleWindowDragOver)
  window.addEventListener('dragleave', handleWindowDragLeave)
  window.addEventListener('drop', handleWindowDrop)
  window.addEventListener('message', handleHostDropMessage)

  // Tauri v2 native OS drag-and-drop (takes precedence over DOM drop when dragDropEnabled is true)
  try {
    unlistenTauriDrag = await getCurrentWindow().onDragDropEvent((event) => {
      if (!props.active) return
      const kind = event.payload.type
      if (kind === 'enter' || kind === 'over') {
        isDragging.value = true
      } else if (kind === 'leave') {
        isDragging.value = false
      } else if (kind === 'drop') {
        isDragging.value = false
        if (event.payload.paths?.length) {
          void handleSendDroppedPaths(event.payload.paths)
        }
      }
    })
  } catch {
    // embedded iframe or browser dev mode
  }
})

onUnmounted(() => {
  window.removeEventListener('paste', handlePaste, true)
  window.removeEventListener('keydown', handleCtrlVKeydown, true)
  window.removeEventListener('keydown', handleEscapeLightbox, true)
  window.removeEventListener('dragenter', handleWindowDragEnter)
  window.removeEventListener('dragover', handleWindowDragOver)
  window.removeEventListener('dragleave', handleWindowDragLeave)
  window.removeEventListener('drop', handleWindowDrop)
  window.removeEventListener('message', handleHostDropMessage)
  unlistenTauriDrag?.()
  for (const url of createdBlobUrls) URL.revokeObjectURL(url)
})
</script>

<template>
  <div class="im-workspace">
    <!-- 左侧频道与服务状态侧栏 -->
    <aside class="channel-sidebar">
      <div class="sidebar-head">
        <span class="sidebar-title">消息频道</span>
        <button type="button" class="icon-btn" title="新建频道" @click="openCreateRoom">
          <HubIcon name="plus" :size="15" />
        </button>
      </div>

      <div class="channel-list">
        <button
          v-for="r in snapshot.rooms"
          :key="r.id"
          type="button"
          class="channel-item"
          :class="{ active: r.id === snapshot.active_room_id }"
          @click="emit('select-room', r.id)"
          @contextmenu="onRoomContextMenu($event, r)"
        >
          <HubIcon :name="r.restrict_users ? 'lock' : 'hash'" :size="14" class="ch-ico" />
          <span class="ch-name">{{ r.name }}</span>
          <span v-if="r.message_count" class="ch-count">{{ r.message_count }}</span>
        </button>
      </div>

      <!-- 底部服务状态卡 -->
      <div class="service-card">
        <div class="srv-row">
          <span class="srv-state" :class="snapshot.running ? 'on' : 'off'">
            <span class="srv-dot" />
            {{ snapshot.running ? `运行中 :${snapshot.port}` : '服务已停止' }}
          </span>
          <button
            type="button"
            class="srv-toggle"
            :disabled="busy"
            :title="snapshot.running ? '停止服务' : '启动服务'"
            @click="emit('toggle-server')"
          >
            {{ snapshot.running ? '停止' : '启动' }}
          </button>
        </div>

        <button
          v-if="snapshot.running && snapshot.lan_url"
          type="button"
          class="srv-url"
          title="点击复制局域网访问地址"
          @click="copyText(snapshot.lan_url).then(() => emit('notify', '局域网地址已复制'))"
        >
          <span class="srv-url-text">{{ snapshot.lan_url }}</span>
          <HubIcon name="copy" :size="12" />
        </button>

        <div class="srv-foot">
          <button
            type="button"
            class="srv-chip"
            :disabled="!snapshot.running"
            @click="emit('open-connect-qr')"
          >
            <HubIcon name="qr" :size="12" />
            <span>扫码接入</span>
          </button>
          <button
            v-if="snapshot.config.https_enabled"
            type="button"
            class="srv-chip"
            :class="{ ok: snapshot.tls.active }"
            @click="emit('open-cert')"
          >
            <HubIcon name="shield" :size="12" />
            <span>HTTPS</span>
          </button>
        </div>
      </div>
    </aside>

    <!-- 中间会话主区 -->
    <section class="chat-stage">
      <header class="chat-header">
        <div class="ch-head-left">
          <HubIcon :name="activeRoom?.restrict_users ? 'lock' : 'hash'" :size="16" class="ch-head-ico" />
          <strong class="ch-head-name">{{ activeRoom?.name || '随手传' }}</strong>
          <button
            v-if="activeRoom"
            type="button"
            class="head-meta-btn"
            title="编辑频道名称与可见成员"
            @click="openEditRoom(activeRoom)"
          >
            {{
              activeRoom.restrict_users
                ? `私有 · ${activeRoom.allowed_users.length} 人可见`
                : snapshot.config.auth_mode === 'account'
                  ? '全员可见'
                  : '局域网互通'
            }}
          </button>
        </div>

        <div class="ch-head-right">
          <button
            type="button"
            class="head-btn"
            title="打开本地收件目录"
            @click="handleOpenReceiveDir"
          >
            <HubIcon name="folder-open" :size="15" />
          </button>
          <button
            type="button"
            class="head-btn member-toggle"
            :class="{ active: showMembers }"
            title="显示/隐藏频道成员"
            @click="showMembers = !showMembers"
          >
            <HubIcon name="users" :size="15" />
            <span>{{ onlineMembers.length }}/{{ totalMembers }}</span>
          </button>
          <button
            type="button"
            class="head-btn"
            title="更多频道操作"
            @click="onFeedContextMenu($event)"
          >
            <HubIcon name="more" :size="15" />
          </button>
        </div>
      </header>

      <!-- 消息流 -->
      <div ref="feedRef" class="chat-feed" @contextmenu="onFeedContextMenu">
        <div v-if="!snapshot.messages.length" class="empty-chat">
          <div class="empty-ico">
            <HubIcon name="chat" :size="24" />
          </div>
          <div class="empty-title">{{ activeRoom?.name || '随手传' }} 暂无消息</div>
          <p>支持发送文本、Ctrl+V 直接粘贴截图、拖拽文件，或点击左下角扫码让手机加入同一频道。</p>
        </div>

        <div
          v-for="(m, idx) in snapshot.messages"
          :key="m.id"
          class="msg-row"
          :class="{ mine: m.from_host, grouped: isGroupedWithPrev(idx) }"
          @contextmenu="onMessageContextMenu($event, m)"
        >
          <div
            v-if="!isGroupedWithPrev(idx)"
            class="avatar"
            :style="{ background: avatarTone(m.from_host ? '__host__' : m.sender_name) }"
          >
            {{ avatarText(m.sender_name) }}
          </div>
          <div v-else class="avatar-spacer" />

          <div class="msg-col">
            <div v-if="!isGroupedWithPrev(idx)" class="msg-head">
              <span class="msg-sender">{{ m.sender_name }}</span>
              <span class="msg-time">{{ m.time_label }}</span>
              <span v-if="!m.from_host" class="msg-ip">{{ m.sender_ip }}</span>
            </div>

            <div class="msg-body-wrap">
              <div class="msg-bubble">
                <div v-if="m.text" class="msg-text selectable">
                  <template v-for="(seg, sIdx) in splitLinks(m.text)" :key="sIdx">
                    <a
                      v-if="seg.isLink"
                      href="#"
                      class="msg-link"
                      @click.prevent="handleOpenLink(seg.text)"
                    >
                      {{ seg.text }}
                    </a>
                    <span v-else>{{ seg.text }}</span>
                  </template>
                </div>

                <div v-if="m.attachment" class="att-wrap">
                  <img
                    v-if="m.attachment.is_image && m.attachment.local_exists && imageDataUrls[m.attachment.id]"
                    :src="imageDataUrls[m.attachment.id]"
                    :alt="m.attachment.filename"
                    class="att-img"
                    @click="lightboxUrl = imageDataUrls[m.attachment.id]"
                  />
                  <div class="file-box">
                    <div class="file-icon-box">
                      <HubIcon :name="m.attachment.is_image ? 'image' : 'file'" :size="16" />
                    </div>
                    <div class="file-meta">
                      <div class="file-name selectable">{{ m.attachment.filename }}</div>
                      <div class="file-sub">
                        {{ m.attachment.size_label }}
                        <span v-if="!m.attachment.local_exists" class="missing"> · 本地已移走</span>
                      </div>
                    </div>
                    <button
                      v-if="m.attachment.local_exists"
                      type="button"
                      class="file-loc-btn"
                      title="在资源管理器中定位"
                      @click="handleReveal(m.attachment.id)"
                    >
                      <HubIcon name="folder-open" :size="14" />
                    </button>
                  </div>
                </div>
              </div>

              <!-- 悬浮快捷操作条 -->
              <div class="hover-bar">
                <button
                  v-if="m.text"
                  type="button"
                  class="hover-btn"
                  title="复制文字"
                  @click="copyText(m.text).then(() => emit('notify', '文字已复制'))"
                >
                  <HubIcon name="copy" :size="13" />
                </button>
                <button
                  v-if="m.attachment?.local_exists"
                  type="button"
                  class="hover-btn"
                  title="打开文件位置"
                  @click="handleReveal(m.attachment.id)"
                >
                  <HubIcon name="folder-open" :size="13" />
                </button>
                <button
                  type="button"
                  class="hover-btn del"
                  title="删除消息"
                  @click="handleDeleteMessage(m)"
                >
                  <HubIcon name="trash" :size="13" />
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      <!-- 底部统一 IM 输入区 -->
      <div class="composer">
        <div v-if="!snapshot.running" class="stopped-bar">
          <span>局域网服务已停止，当前无法发送消息或文件</span>
          <button type="button" class="stopped-start" :disabled="busy" @click="emit('toggle-server')">
            启动服务
          </button>
        </div>

        <div v-if="uploading" class="prog-track">
          <div class="prog-fill" :style="{ width: `${uploadPercent}%` }" />
        </div>

        <div class="composer-tools">
          <button
            type="button"
            class="tool-btn"
            title="发送本地文件"
            :disabled="!snapshot.running || uploading"
            @click="handlePickFiles"
          >
            <HubIcon name="paperclip" :size="15" />
            <span>文件</span>
          </button>
          <button
            type="button"
            class="tool-btn"
            title="直接发送系统剪贴板中的截图、图片或已复制的文件 (Ctrl+V)"
            :disabled="!snapshot.running || uploading"
            @click="handlePasteSystemClipboard(false)"
          >
            <HubIcon name="clipboard" :size="15" />
            <span>粘贴剪贴板</span>
          </button>
          <button
            type="button"
            class="tool-btn"
            title="打开收件目录"
            @click="handleOpenReceiveDir"
          >
            <HubIcon name="folder-open" :size="15" />
            <span>收件目录</span>
          </button>
          <span class="tool-hint">Enter 发送 · Ctrl+V 粘贴截图/文件</span>
        </div>

        <div class="composer-input-wrap">
          <textarea
            ref="composerInputRef"
            v-model="draftText"
            rows="2"
            :disabled="!snapshot.running"
            :placeholder="snapshot.running ? `发送消息到 #${activeRoom?.name || '随手传'}…` : '服务已停止'"
            @contextmenu="onComposerContextMenu"
            @keydown.enter.exact.prevent="handleSendText"
          />
          <button
            type="button"
            class="send-btn"
            :disabled="!snapshot.running || sending || !draftText.trim()"
            title="发送消息 (Enter)"
            @click="handleSendText"
          >
            <HubIcon name="send" :size="15" />
          </button>
        </div>
      </div>
    </section>

    <!-- 右侧成员在线状态侧栏 -->
    <aside v-if="showMembers" class="member-sidebar">
      <div class="sidebar-head">
        <span class="sidebar-title">频道成员</span>
        <span class="member-cnt">{{ onlineMembers.length }}/{{ totalMembers }}</span>
      </div>

      <div class="member-scroll">
        <div v-if="onlineMembers.length" class="member-group">
          <div class="group-label">在线 — {{ onlineMembers.length }}</div>
          <div
            v-for="mb in onlineMembers"
            :key="mb.key"
            class="member-row"
            @contextmenu="onMemberContextMenu($event, mb)"
          >
            <div class="m-avatar" :style="{ background: avatarTone(mb.is_host ? '__host__' : mb.display_name) }">
              {{ avatarText(mb.display_name) }}
              <span class="m-status on" />
            </div>
            <div class="m-info">
              <div class="m-name">{{ mb.display_name }}</div>
              <div class="m-sub">{{ mb.is_host ? '本机主机' : mb.ips[0] || '在线' }}</div>
            </div>
          </div>
        </div>

        <div v-if="offlineMembers.length" class="member-group">
          <div class="group-label">离线 — {{ offlineMembers.length }}</div>
          <div
            v-for="mb in offlineMembers"
            :key="mb.key"
            class="member-row offline"
            @contextmenu="onMemberContextMenu($event, mb)"
          >
            <div class="m-avatar" :style="{ background: avatarTone(mb.display_name) }">
              {{ avatarText(mb.display_name) }}
              <span class="m-status" />
            </div>
            <div class="m-info">
              <div class="m-name">{{ mb.display_name }}</div>
              <div class="m-sub">@{{ mb.username }} · 离线</div>
            </div>
          </div>
        </div>
      </div>
    </aside>

    <!-- 拖拽发送遮罩 -->
    <div v-if="isDragging" class="drop-mask">
      松开即可将文件发送到 #{{ activeRoom?.name || '随手传' }}
    </div>

    <!-- 新建/编辑频道弹窗 -->
    <div v-if="roomDialog.open" class="overlay" @click.self="roomDialog.open = false">
      <section class="dialog room-dialog">
        <header class="dialog-head">
          <strong>{{ roomDialog.id ? '频道名称与可见权限' : '新建频道' }}</strong>
          <Button variant="ghost" size="icon-sm" @click="roomDialog.open = false">
            <HubIcon name="x" :size="15" />
          </Button>
        </header>
        <div class="dialog-body form-grid">
          <label>频道名称</label>
          <input v-model="roomDialog.name" placeholder="例如：项目临时群" maxlength="32" />

          <label>可见范围</label>
          <div class="col">
            <label class="chk">
              <input v-model="roomDialog.restrictUsers" type="checkbox" />
              仅限指定成员可见（账号登录模式下生效）
            </label>
            <div v-if="roomDialog.restrictUsers" class="user-pick-box">
              <label v-for="u in snapshot.users" :key="u.username" class="chk">
                <input
                  type="checkbox"
                  :checked="roomDialog.allowed_users.includes(u.username)"
                  @change="toggleRoomUser(u.username)"
                />
                {{ u.display_name }} (@{{ u.username }})
              </label>
              <span v-if="!snapshot.users.length" class="hint">
                暂无成员账号，请先在「成员与权限」中创建。
              </span>
            </div>
          </div>
        </div>
        <footer class="dialog-foot">
          <Button size="sm" variant="outline" @click="roomDialog.open = false">取消</Button>
          <Button size="sm" @click="submitRoomDialog">保存</Button>
        </footer>
      </section>
    </div>

    <!-- 图片大图预览 -->
    <div v-if="lightboxUrl" class="overlay" @click="lightboxUrl = ''">
      <img :src="lightboxUrl" class="lightbox-img" />
    </div>
  </div>
</template>

<style scoped>
.im-workspace {
  position: relative;
  flex: 1;
  min-height: 0;
  min-width: 0;
  display: flex;
  overflow: hidden;
}

/* 左侧频道列表 */
.channel-sidebar {
  width: 184px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  border-right: 1px solid var(--border);
  background: var(--surface-subtle);
}
.sidebar-head {
  height: 44px;
  padding: 0 10px 0 12px;
  border-bottom: 1px solid var(--border);
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-shrink: 0;
}
.sidebar-title {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text);
}
.icon-btn {
  width: 26px;
  height: 26px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  display: grid;
  place-items: center;
  cursor: pointer;
}
.icon-btn:hover {
  background: var(--surface-container, var(--surface));
  color: var(--text);
}
.channel-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.channel-item {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 7px 9px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}
.channel-item:hover {
  background: var(--surface-container, var(--surface));
  color: var(--text);
}
.channel-item.active {
  background: color-mix(in srgb, var(--primary) 13%, var(--surface));
  color: var(--text);
  font-weight: 600;
}
.ch-ico {
  flex-shrink: 0;
  opacity: 0.72;
}
.ch-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.ch-count {
  font-size: 10.5px;
  padding: 0 5px;
  border-radius: 999px;
  background: var(--surface);
  color: var(--text-muted);
}

/* 左侧底部服务状态卡 */
.service-card {
  padding: 9px 10px;
  border-top: 1px solid var(--border);
  background: var(--surface);
  display: flex;
  flex-direction: column;
  gap: 6px;
  flex-shrink: 0;
}
.srv-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}
.srv-state {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 11.5px;
  font-weight: 600;
  white-space: nowrap;
}
.srv-state.on {
  color: var(--success);
}
.srv-state.off {
  color: var(--danger);
}
.srv-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}
.srv-toggle {
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 5px;
  cursor: pointer;
}
.srv-toggle:hover:not(:disabled) {
  color: var(--text);
  border-color: var(--border-strong);
}
.srv-url {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 4px;
  width: 100%;
  padding: 4px 7px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 10.5px;
  cursor: pointer;
}
.srv-url:hover {
  color: var(--text);
  border-color: var(--border-strong);
}
.srv-url-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.srv-foot {
  display: flex;
  gap: 5px;
}
.srv-chip {
  flex: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  padding: 4px 6px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-size: 11px;
  cursor: pointer;
}
.srv-chip:hover:not(:disabled) {
  color: var(--text);
  border-color: var(--border-strong);
}
.srv-chip.ok {
  color: var(--success);
}
.srv-chip:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

/* 中间聊天区 */
.chat-stage {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.chat-header {
  height: 44px;
  padding: 0 12px;
  border-bottom: 1px solid var(--border);
  background: var(--surface);
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-shrink: 0;
}
.ch-head-left {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.ch-head-ico {
  color: var(--text-muted);
  flex-shrink: 0;
}
.ch-head-name {
  font-size: 13.5px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.head-meta-btn {
  border: 0;
  background: var(--surface-subtle);
  color: var(--text-muted);
  font-size: 11px;
  padding: 2px 7px;
  border-radius: 5px;
  cursor: pointer;
  white-space: nowrap;
}
.head-meta-btn:hover {
  color: var(--text);
}
.ch-head-right {
  display: flex;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}
.head-btn {
  height: 28px;
  padding: 0 7px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  cursor: pointer;
}
.head-btn:hover {
  background: var(--surface-subtle);
  color: var(--text);
}
.head-btn.active {
  background: var(--surface-subtle);
  color: var(--text);
}

/* 消息流 */
.chat-feed {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 16px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.empty-chat {
  margin: auto;
  max-width: 320px;
  text-align: center;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  color: var(--text-muted);
}
.empty-ico {
  width: 44px;
  height: 44px;
  border-radius: 12px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  display: grid;
  place-items: center;
}
.empty-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text);
}
.empty-chat p {
  margin: 0;
  font-size: 12px;
  line-height: 1.6;
}
.msg-row {
  display: flex;
  align-items: flex-start;
  gap: 9px;
}
.msg-row.grouped {
  margin-top: -8px;
}
.msg-row.mine {
  flex-direction: row-reverse;
}
.avatar {
  width: 30px;
  height: 30px;
  border-radius: 8px;
  color: #fff;
  font-size: 12px;
  font-weight: 700;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  margin-top: 2px;
}
.avatar-spacer {
  width: 30px;
  flex-shrink: 0;
}
.msg-col {
  max-width: min(76%, 520px);
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.msg-row.mine .msg-col {
  align-items: flex-end;
}
.msg-head {
  display: flex;
  align-items: baseline;
  gap: 6px;
  font-size: 11px;
  color: var(--text-muted);
}
.msg-row.mine .msg-head {
  flex-direction: row-reverse;
}
.msg-sender {
  font-weight: 600;
  color: var(--text);
  font-size: 12px;
}
.msg-ip {
  font-family: var(--font-mono);
  font-size: 10.5px;
  opacity: 0.7;
}
.msg-body-wrap {
  position: relative;
  display: flex;
  align-items: flex-end;
  gap: 6px;
}
.msg-row.mine .msg-body-wrap {
  flex-direction: row-reverse;
}
.msg-bubble {
  padding: 8px 11px;
  border-radius: 10px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  font-size: 13px;
  line-height: 1.52;
  word-break: break-word;
  white-space: pre-wrap;
}
.msg-row.mine .msg-bubble {
  background: color-mix(in srgb, var(--primary) 13%, var(--surface-subtle));
  border-color: color-mix(in srgb, var(--primary) 30%, var(--border));
}
.msg-link {
  color: #60a5fa;
  text-decoration: underline;
}
.att-wrap {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.att-img {
  max-width: 240px;
  max-height: 200px;
  border-radius: 7px;
  cursor: pointer;
  object-fit: contain;
  background: #0b0d12;
  display: block;
}
.file-box {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 7px;
  background: var(--surface);
  border: 1px solid var(--border);
  min-width: 190px;
}
.file-icon-box {
  width: 30px;
  height: 30px;
  border-radius: 6px;
  background: var(--surface-subtle);
  color: var(--text-muted);
  display: grid;
  place-items: center;
  flex-shrink: 0;
}
.file-meta {
  flex: 1;
  min-width: 0;
}
.file-name {
  font-size: 12px;
  font-weight: 600;
  word-break: break-all;
}
.file-sub {
  font-size: 10.5px;
  color: var(--text-muted);
}
.missing {
  color: var(--warning);
}
.file-loc-btn {
  width: 26px;
  height: 26px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  display: grid;
  place-items: center;
  cursor: pointer;
}
.file-loc-btn:hover {
  background: var(--surface-subtle);
  color: var(--text);
}

/* 悬浮操作条 */
.hover-bar {
  display: flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--surface);
  opacity: 0;
  pointer-events: none;
  transition: opacity 0.12s;
  flex-shrink: 0;
}
.msg-row:hover .hover-bar {
  opacity: 1;
  pointer-events: auto;
}
.hover-btn {
  width: 22px;
  height: 22px;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--text-muted);
  display: grid;
  place-items: center;
  cursor: pointer;
}
.hover-btn:hover {
  background: var(--surface-subtle);
  color: var(--text);
}
.hover-btn.del:hover {
  color: var(--danger);
}

/* 底部输入区 */
.composer {
  border-top: 1px solid var(--border);
  background: var(--surface);
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
}
.stopped-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 12px;
  background: rgba(239, 68, 68, 0.12);
  border-bottom: 1px solid rgba(239, 68, 68, 0.25);
  color: var(--danger);
  font-size: 11.5px;
}
.stopped-start {
  border: 1px solid rgba(239, 68, 68, 0.45);
  background: transparent;
  color: var(--danger);
  font-size: 11px;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 5px;
  cursor: pointer;
}
.prog-track {
  height: 2px;
  background: var(--surface-subtle);
}
.prog-fill {
  height: 100%;
  background: var(--primary);
  transition: width 0.12s;
}
.composer-tools {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 5px 10px 0;
}
.tool-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 7px;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-size: 11.5px;
  cursor: pointer;
}
.tool-btn:hover:not(:disabled) {
  background: var(--surface-subtle);
  color: var(--text);
}
.tool-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}
.tool-hint {
  margin-left: auto;
  font-size: 10.5px;
  color: var(--text-muted);
  opacity: 0.72;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.composer-input-wrap {
  display: flex;
  align-items: flex-end;
  gap: 8px;
  padding: 5px 12px 10px;
}
.composer-input-wrap textarea {
  flex: 1;
  resize: none;
  border: 0;
  outline: none;
  background: transparent;
  color: var(--text);
  font: inherit;
  font-size: 13px;
  line-height: 1.5;
  padding: 3px 0;
}
.composer-input-wrap textarea:disabled {
  opacity: 0.45;
}
.send-btn {
  width: 32px;
  height: 32px;
  border: 0;
  border-radius: 8px;
  background: var(--primary);
  color: #fff;
  display: grid;
  place-items: center;
  cursor: pointer;
  flex-shrink: 0;
}
.send-btn:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}

/* 右侧成员栏 */
.member-sidebar {
  width: 168px;
  flex-shrink: 0;
  border-left: 1px solid var(--border);
  background: var(--surface-subtle);
  display: flex;
  flex-direction: column;
}
.member-cnt {
  font-size: 11px;
  font-family: var(--font-mono);
  color: var(--text-muted);
}
.member-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 8px 6px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.member-group {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.group-label {
  font-size: 10.5px;
  font-weight: 600;
  color: var(--text-muted);
  padding: 2px 6px 4px;
}
.member-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 6px;
  border-radius: 7px;
  cursor: default;
}
.member-row:hover {
  background: var(--surface-container, var(--surface));
}
.member-row.offline {
  opacity: 0.55;
}
.m-avatar {
  position: relative;
  width: 26px;
  height: 26px;
  border-radius: 7px;
  color: #fff;
  font-size: 11px;
  font-weight: 700;
  display: grid;
  place-items: center;
  flex-shrink: 0;
}
.m-status {
  position: absolute;
  right: -2px;
  bottom: -2px;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-muted);
  border: 2px solid var(--surface-subtle);
}
.m-status.on {
  background: var(--success);
}
.m-info {
  min-width: 0;
  flex: 1;
}
.m-name {
  font-size: 12px;
  font-weight: 500;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.m-sub {
  font-size: 10px;
  color: var(--text-muted);
  font-family: var(--font-mono);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* 响应式适配较窄详情页 */
@media (max-width: 660px) {
  .channel-sidebar {
    width: 148px;
  }
  .tool-hint {
    display: none;
  }
}

.drop-mask {
  position: absolute;
  inset: 10px;
  border: 2px dashed var(--primary);
  border-radius: 10px;
  background: color-mix(in srgb, var(--surface) 90%, transparent);
  display: grid;
  place-items: center;
  font-size: 14px;
  font-weight: 600;
  z-index: 30;
  pointer-events: none;
}

.room-dialog {
  width: min(430px, 100%);
}
.form-grid {
  display: grid;
  grid-template-columns: 74px 1fr;
  gap: 10px 12px;
  align-items: start;
  font-size: 12.5px;
}
.form-grid > label {
  padding-top: 7px;
  color: var(--text-muted);
}
.form-grid input[type='text'],
.form-grid input:not([type]) {
  width: 100%;
  padding: 7px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font-size: 12.5px;
}
.col {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.chk {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  cursor: pointer;
}
.user-pick-box {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--surface-subtle);
  max-height: 150px;
  overflow-y: auto;
}
.hint {
  font-size: 11.5px;
  color: var(--text-muted);
}
.lightbox-img {
  max-width: 90vw;
  max-height: 88vh;
  border-radius: 8px;
  box-shadow: 0 20px 50px rgba(0, 0, 0, 0.55);
}
</style>
