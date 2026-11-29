import { pluginCall, pluginOnEvent } from '@ui-sdk/runtime'

export type AdapterKind = 'ethernet' | 'wifi' | 'hotspot' | 'mesh_vpn' | 'virtual' | 'other'
export type AuthMode = 'quick' | 'account'
export type FolderPermission = 'none' | 'read' | 'read_write'

export interface NetworkInterfaceInfo {
  name: string
  description: string
  ip: string
  prefix_len: number
  has_gateway: boolean
  kind: AdapterKind
  score: number
  recommended: boolean
}

export interface ServerConfig {
  port: number
  preferred_lan_ip: string
  device_name: string
  auth_mode: AuthMode
  access_pin: string
  include_pin_in_qr: boolean
  https_enabled: boolean
  tls_cert_path: string
  tls_key_path: string
  receive_dir: string
  auto_start_on_open: boolean
  notify_on_message: boolean
}

export interface TlsInfoView {
  enabled: boolean
  active: boolean
  using_custom: boolean
  ca_cert_path: string
  cert_guide_url: string
  ca_download_url: string
  san_ips: string[]
  fingerprint_sha256: string
  last_error: string | null
}

export interface UserView {
  username: string
  display_name: string
  enabled: boolean
  created_at_label: string
  active_sessions: number
}

export interface RoomSummary {
  id: string
  name: string
  is_default: boolean
  restrict_users: boolean
  allowed_users: string[]
  message_count: number
}

export interface OnlinePeerInfo {
  conn_id: string
  username: string | null
  display_name: string
  ip: string
  is_host: boolean
  active_room_id: string
  connected_at_label: string
}

export interface RoomMemberStatus {
  key: string
  username: string | null
  display_name: string
  is_host: boolean
  online: boolean
  in_room: boolean
  ips: string[]
  device_count: number
}

export interface AttachmentView {
  id: string
  filename: string
  mime: string
  size: number
  size_label: string
  is_image: boolean
  url: string
  local_exists: boolean
}

export interface ChatMessage {
  id: string
  room_id: string
  sender_name: string
  sender_ip: string
  from_host: boolean
  kind: 'text' | 'image' | 'file'
  text: string
  attachment: AttachmentView | null
  created_at_ms: number
  time_label: string
}

export interface FolderMountInput {
  id: string
  name: string
  root_path: string
  allow_read: boolean
  allow_upload: boolean
  max_upload_mb: number
  enabled: boolean
  restrict_users: boolean
  allowed_users: string[]
  user_permissions: Record<string, FolderPermission>
}

export interface FolderMountView extends FolderMountInput {
  lan_url: string
}

export interface QuickShareInput {
  id: string
  code: string
  name: string
  target_path: string
  is_dir: boolean
  passcode: string
  expires_at_ms: number | null
  max_downloads: number | null
  download_count: number
  enabled: boolean
  created_at_label: string
}

export interface QuickShareView extends QuickShareInput {
  has_passcode: boolean
  lan_url: string
  local_url: string
}

export interface SnapshotView {
  running: boolean
  port: number
  lan_ip: string
  lan_url: string
  qr_connect_url: string
  local_url: string
  online_peers: number
  external_online_count: number
  online_clients: OnlinePeerInfo[]
  room_members: RoomMemberStatus[]
  config: ServerConfig
  tls: TlsInfoView
  interfaces: NetworkInterfaceInfo[]
  rooms: RoomSummary[]
  active_room_id: string
  messages: ChatMessage[]
  mounts: FolderMountView[]
  shares: QuickShareView[]
  users: UserView[]
  effective_receive_dir: string
}

export const getSnapshot = (roomId?: string, autoStart = false) =>
  pluginCall<SnapshotView>('get_snapshot', { room_id: roomId, auto_start: autoStart })

export const startServer = (roomId?: string) =>
  pluginCall<SnapshotView>('start_server', { room_id: roomId })

export const stopServer = (roomId?: string) =>
  pluginCall<SnapshotView>('stop_server', { room_id: roomId })

export const suggestPort = () => pluginCall<number>('suggest_port')
export const refreshInterfaces = () => pluginCall<NetworkInterfaceInfo[]>('refresh_interfaces')

export const saveConfig = (config: ServerConfig, roomId?: string) =>
  pluginCall<SnapshotView>('save_config', { config, room_id: roomId })

export const regenerateTlsCert = (roomId?: string) =>
  pluginCall<SnapshotView>('regenerate_tls_cert', { room_id: roomId })

export const trustWindowsCa = () =>
  pluginCall<{ message: string }>('trust_windows_ca')

export const openTlsDir = () => pluginCall<void>('open_tls_dir')

export const pickPemFile = (title?: string) =>
  pluginCall<string | null>('pick_pem_file', { title })

export const setAuthMode = (mode: AuthMode, roomId?: string) =>
  pluginCall<SnapshotView>('set_auth_mode', { mode, room_id: roomId })

export const addUser = (payload: {
  username: string
  display_name: string
  password: string
  roomId?: string
}) =>
  pluginCall<SnapshotView>('add_user', {
    username: payload.username,
    display_name: payload.display_name,
    password: payload.password,
    room_id: payload.roomId,
  })

export const updateUser = (payload: {
  username: string
  display_name?: string
  enabled?: boolean
  new_password?: string
  roomId?: string
}) =>
  pluginCall<SnapshotView>('update_user', {
    username: payload.username,
    display_name: payload.display_name,
    enabled: payload.enabled,
    new_password: payload.new_password,
    room_id: payload.roomId,
  })

export const deleteUser = (username: string, roomId?: string) =>
  pluginCall<SnapshotView>('delete_user', { username, room_id: roomId })

export const kickUser = (username: string, roomId?: string) =>
  pluginCall<SnapshotView>('kick_user', { username, room_id: roomId })

export const setUserAccess = (payload: {
  username: string
  room_ids: string[]
  folder_perms: Record<string, FolderPermission>
  roomId?: string
}) =>
  pluginCall<SnapshotView>('set_user_access', {
    username: payload.username,
    room_ids: payload.room_ids,
    folder_perms: payload.folder_perms,
    room_id: payload.roomId,
  })

export const createRoom = (name: string, allowedUsers: string[] = [], restrictUsers?: boolean) =>
  pluginCall<{ room: RoomSummary; snapshot: SnapshotView }>('create_room', {
    name,
    allowed_users: allowedUsers,
    restrict_users: restrictUsers ?? allowedUsers.length > 0,
  })

export const updateRoom = (
  id: string,
  name: string,
  allowedUsers: string[],
  restrictUsers?: boolean,
) =>
  pluginCall<SnapshotView>('update_room', {
    id,
    name,
    allowed_users: allowedUsers,
    restrict_users: restrictUsers ?? allowedUsers.length > 0,
  })

export const deleteRoom = (id: string) => pluginCall<SnapshotView>('delete_room', { id })

export const sendText = (roomId: string, text: string) =>
  pluginCall<{ message: ChatMessage; snapshot: SnapshotView }>('send_text', {
    room_id: roomId,
    text,
  })

export const sendLocalFiles = (roomId: string, paths: string[]) =>
  pluginCall<SnapshotView>('send_local_files', { room_id: roomId, paths })

export const uploadChunkBegin = (roomId: string, filename: string) =>
  pluginCall<{ upload_id: string }>('upload_chunk_begin', { room_id: roomId, filename }, 10_000)

export const uploadChunkAppend = (uploadId: string, dataBase64: string) =>
  pluginCall<{ written: number }>(
    'upload_chunk_append',
    { upload_id: uploadId, data_base64: dataBase64 },
    15_000,
  )

export const uploadChunkFinish = (uploadId: string, roomId: string, text = '') =>
  pluginCall<{ message: ChatMessage; snapshot: SnapshotView }>(
    'upload_chunk_finish',
    { upload_id: uploadId, room_id: roomId, text },
    15_000,
  )

export const uploadChunkAbort = (uploadId: string) =>
  pluginCall<void>('upload_chunk_abort', { upload_id: uploadId }, 5_000)

export const pasteFromSystemClipboard = (roomId: string) =>
  pluginCall<{
    kind: 'image' | 'files' | 'none'
    count: number
    snapshot?: SnapshotView
  }>('paste_from_system_clipboard', { room_id: roomId }, 15_000)

export const getAttachmentDataUrl = (id: string) =>
  pluginCall<{
    data_url?: string
    chunked?: boolean
    mime?: string
    size?: number
  }>('get_attachment_data_url', { id }, 15_000)

export const getAttachmentChunk = (id: string, offset: number, length = 512 * 1024) =>
  pluginCall<{
    data_base64: string
    read: number
    total: number
    mime: string
    eof: boolean
  }>('get_attachment_chunk', { id, offset, length }, 15_000)

export const deleteMessage = (id: string, roomId: string) =>
  pluginCall<SnapshotView>('delete_message', { id, room_id: roomId })

export const clearRoom = (roomId: string) =>
  pluginCall<SnapshotView>('clear_room', { room_id: roomId })

export const saveMount = (mount: FolderMountInput, roomId?: string) =>
  pluginCall<SnapshotView>('save_mount', { mount, room_id: roomId })

export const deleteMount = (id: string, roomId?: string) =>
  pluginCall<SnapshotView>('delete_mount', { id, room_id: roomId })

export const saveShare = (share: QuickShareInput, roomId?: string) =>
  pluginCall<{ saved: QuickShareInput; snapshot: SnapshotView }>('save_share', {
    share,
    room_id: roomId,
  })

export const deleteShare = (id: string, roomId?: string) =>
  pluginCall<SnapshotView>('delete_share', { id, room_id: roomId })

export const getQrSvg = (text: string) => pluginCall<{ svg: string }>('get_qr_svg', { text })
export const pickDirectory = (title?: string) =>
  pluginCall<string | null>('pick_directory', { title })
export const pickFiles = () => pluginCall<string[]>('pick_files')
export const revealAttachment = (id: string) => pluginCall<void>('reveal_attachment', { id })
export const openReceiveDir = () => pluginCall<void>('open_receive_dir')
export const copyText = (text: string) => pluginCall<void>('copy_text', { text })
export const openUrl = (url: string) => pluginCall<void>('open_url', { url })
export const onHubUpdated = (cb: (payload: { event?: string }) => void) =>
  pluginOnEvent<{ event?: string }>('hub_updated', cb)
