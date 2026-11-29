import { pluginCall } from '../../../ui-sdk/runtime'

export interface ProxyEnvValues {
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
  present_keys: string[]
}

export interface ProxyConfig {
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
}

export interface ProxyProfile {
  id: string
  name: string
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
  manage_no_proxy: boolean
}

export interface ProxyProfileInput {
  id: string
  name: string
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
  manage_no_proxy: boolean
}

export interface SystemProxyInfo {
  enabled: boolean
  raw_server: string
  raw_override: string
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
}

export interface EnvWriteReport {
  broadcast_ok: boolean
  updated_keys: string[]
  removed_keys: string[]
}

export interface StateSnapshot {
  status: 'active' | 'disabled' | 'external'
  enabled: boolean
  matched_profile_id: string | null
  active_profile_id: string | null
  current_env: ProxyEnvValues
  draft: ProxyConfig
  manage_no_proxy: boolean
  quick_mode: boolean
  profiles: ProxyProfile[]
  system_proxy: SystemProxyInfo
  last_write?: EnvWriteReport
}

export interface ProxyEndpointTestResult {
  field: string
  url: string
  ok: boolean
  latency_ms: number | null
  message: string
}

export interface DetectedLocalProxy {
  port: number
  label: string
  protocol: string
  url: string
  latency_ms: number
}

export type ShellKind = 'powershell' | 'cmd' | 'bash'

export function getState(): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('get_state', {})
}

export function applyConfig(payload: {
  http_proxy: string
  https_proxy: string
  all_proxy: string
  no_proxy: string
  manage_no_proxy: boolean
  quick_mode: boolean
  active_profile_id?: string | null
}): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('apply_config', payload, 12_000)
}

export function clearProxy(clearNoProxy: boolean): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('clear_proxy', { clear_no_proxy: clearNoProxy }, 12_000)
}

export function toggleProxy(): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('toggle_proxy', {}, 12_000)
}

export function saveProfile(profile: ProxyProfileInput): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('save_profile', { profile })
}

export function deleteProfile(id: string): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('delete_profile', { id })
}

export function activateProfile(id: string): Promise<StateSnapshot> {
  return pluginCall<StateSnapshot>('activate_profile', { id }, 12_000)
}

export function detectSystemProxy(): Promise<SystemProxyInfo> {
  return pluginCall<SystemProxyInfo>('detect_system_proxy', {})
}

export function scanLocalPorts(): Promise<DetectedLocalProxy[]> {
  return pluginCall<DetectedLocalProxy[]>('scan_local_ports', {}, 8_000)
}

export function testProxy(payload: {
  http_proxy: string
  https_proxy: string
  all_proxy: string
}): Promise<ProxyEndpointTestResult[]> {
  return pluginCall<ProxyEndpointTestResult[]>('test_proxy', payload, 12_000)
}

function escapeSingleQuoted(value: string): string {
  return value.replace(/'/g, "''")
}

function escapeBashSingleQuoted(value: string): string {
  return value.replace(/'/g, "'\\''")
}

export function buildShellSnippet(
  shell: ShellKind,
  action: 'apply' | 'clear',
  config: ProxyConfig,
  includeNoProxy: boolean
): string {
  const entries: Array<[string, string]> = [
    ['HTTP_PROXY', config.http_proxy.trim()],
    ['HTTPS_PROXY', config.https_proxy.trim()],
    ['ALL_PROXY', config.all_proxy.trim()]
  ]
  if (includeNoProxy) {
    entries.push(['NO_PROXY', config.no_proxy.trim()])
  }

  if (action === 'clear') {
    const keys = entries.map(([k]) => k)
    if (shell === 'powershell') {
      return keys.map((k) => `Remove-Item Env:${k} -ErrorAction SilentlyContinue`).join('\n')
    }
    if (shell === 'cmd') {
      return keys.map((k) => `set ${k}=`).join('\n')
    }
    const lower = keys.map((k) => k.toLowerCase())
    return `unset ${[...keys, ...lower].join(' ')}`
  }

  const activeEntries = entries.filter(([, v]) => v.length > 0)
  if (activeEntries.length === 0) {
    return '# 当前没有可生成的代理地址'
  }

  if (shell === 'powershell') {
    return activeEntries
      .map(([k, v]) => `$env:${k} = '${escapeSingleQuoted(v)}'`)
      .join('\n')
  }
  if (shell === 'cmd') {
    return activeEntries.map(([k, v]) => `set ${k}=${v}`).join('\n')
  }
  return activeEntries
    .map(
      ([k, v]) =>
        `export ${k}='${escapeBashSingleQuoted(v)}' ${k.toLowerCase()}='${escapeBashSingleQuoted(v)}'`
    )
    .join('\n')
}
