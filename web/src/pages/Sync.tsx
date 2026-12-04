import { useEffect, useState } from 'react'
import {
  Plus, Trash2, RefreshCw, Check, Diff, Play, Server,
  Key, Lock, Network, ChevronDown, ChevronRight, Terminal, FolderOpen, StickyNote, Settings
} from 'lucide-react'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'

const ADAPTERS = ['pi', 'opencode', 'claude', 'codex', 'omp', 'dsh', 'picoclaw', 'crush', 'openclaw', 'hermes']

interface Host {
  name: string
  host: string
  port: number
  user: string
  auth_type: 'key' | 'password'
  key_path: string
  password: string
  ssh_alias: string
  platform: 'win' | 'unix' | 'macos'
  notes: string
}

interface AdapterInstance {
  name: string
  host: string
  path: string
}

// 全局 Agent 配置（默认值，所有 agent 共用）—— 学 cc-switch：全局默认 + 单点覆盖
interface AgentGlobalConfig {
  context_window: number
  max_tokens: number
  reasoning: boolean
  default_input_modes: string[]
  image_models: string[]
  include_models: string[]
  exclude_models: string[]
}

// 单点覆盖（每个 Adapter 可选，不填=用全局）
interface AdapterOverride {
  enabled: boolean
  context_window?: number
  max_tokens?: number
  reasoning?: boolean
  default_input_modes?: string[]
  image_models?: string[]
  // 工具专属
  auto_compact_token_limit?: number   // Codex 专属
}

const DEFAULT_AGENT_CONFIG: AgentGlobalConfig = {
  context_window: 256000,
  max_tokens: 16384,
  reasoning: false,
  default_input_modes: ['text'],
  image_models: [],
  include_models: [],
  exclude_models: [],
}

function defaultOverride(): AdapterOverride {
  return { enabled: false }
}

/** 解析 ssh 串（[user@]host[:port]）；解析不出就留空，不猜主机 */
function parseSsh(ssh: string): { user: string; host: string; port: number } {
  const at = ssh.lastIndexOf('@')
  const user = at >= 0 ? ssh.slice(0, at) : ''
  const rest = at >= 0 ? ssh.slice(at + 1) : ssh
  const colon = rest.lastIndexOf(':')
  const host = colon >= 0 ? rest.slice(0, colon) : rest
  const port = colon >= 0 ? parseInt(rest.slice(colon + 1), 10) : 22
  return { user, host, port: Number.isFinite(port) && port > 0 ? port : 22 }
}

/**
 * 后端 GET /api/sync/config 返回 {ok, config}，config 是 myapi-config.yaml 解析后的对象：
 *   hosts: { <名字>: { ssh, platform, ... } }        —— 映射 → Host[]
 *   adapter_instances: { <adapter>: [{ name, host, path }] } —— 映射 → 实例数组
 *   myapi: { context_window, max_tokens, ... }       —— 全局 Agent 配置
 * 绝不从顶层 hosts/instances/agentConfig 读（那是旧字段名，读不到）。
 */
function mapConfig(config: any): {
  hosts: Host[]
  instances: Record<string, AdapterInstance[]>
  agentConfig: AgentGlobalConfig
} {
  const rawHosts = config?.hosts && typeof config.hosts === 'object' ? config.hosts : {}
  const hosts: Host[] = Object.entries(rawHosts).map(([name, raw]: [string, any]) => {
    const ssh = String(raw?.ssh ?? '')
    const parsed = parseSsh(ssh)
    const platform = raw?.platform === 'win' || raw?.platform === 'macos' ? raw.platform : 'unix'
    return {
      name,
      host: String(raw?.host ?? parsed.host),
      port: Number(raw?.port ?? parsed.port),
      user: String(raw?.user ?? parsed.user),
      auth_type: raw?.auth_type === 'password' ? 'password' : 'key',
      key_path: String(raw?.key_path ?? '~/.ssh/id_ed25519'),
      password: String(raw?.password ?? ''),
      ssh_alias: String(raw?.ssh_alias ?? ssh),
      platform,
      notes: String(raw?.notes ?? ''),
    }
  })

  const rawInstances = config?.adapter_instances && typeof config.adapter_instances === 'object'
    ? config.adapter_instances : {}
  const instances: Record<string, AdapterInstance[]> = {}
  Object.entries(rawInstances).forEach(([adapter, list]: [string, any]) => {
    if (!Array.isArray(list)) return
    instances[adapter] = list.filter(i => i && typeof i === 'object').map((i: any) => ({
      name: String(i.name ?? ''),
      host: String(i.host ?? ''),
      path: String(i.path ?? ''),
    }))
  })

  const m = config?.myapi ?? {}
  const agentConfig: AgentGlobalConfig = {
    context_window: Number(m.context_window ?? DEFAULT_AGENT_CONFIG.context_window),
    max_tokens: Number(m.max_tokens ?? DEFAULT_AGENT_CONFIG.max_tokens),
    reasoning: Boolean(m.reasoning ?? DEFAULT_AGENT_CONFIG.reasoning),
    default_input_modes: Array.isArray(m.default_input_modes) ? m.default_input_modes.map(String) : [...DEFAULT_AGENT_CONFIG.default_input_modes],
    image_models: Array.isArray(m.image_models) ? m.image_models.map(String) : [],
    include_models: Array.isArray(m.include_models) ? m.include_models.map(String) : [],
    exclude_models: Array.isArray(m.exclude_models) ? m.exclude_models.map(String) : [],
  }
  return { hosts, instances, agentConfig }
}

const EMPTY_CONFIG = {
  hosts: [] as Host[],
  instances: {} as Record<string, AdapterInstance[]>,
  agentConfig: DEFAULT_AGENT_CONFIG,
}

export default function Sync() {
  const [hosts, setHosts] = useState<Host[]>([])
  const [instances, setInstances] = useState<Record<string, AdapterInstance[]>>({})
  const [expandedAdapters, setExpandedAdapters] = useState<Set<string>>(new Set())
  const [expandedHosts, setExpandedHosts] = useState<Set<number>>(new Set())
  const [busy, setBusy] = useState(false)
  const [logs, setLogs] = useState<string[]>([])
  const [agentConfig, setAgentConfig] = useState<AgentGlobalConfig>(DEFAULT_AGENT_CONFIG)
  const [overrides, setOverrides] = useState<Record<string, AdapterOverride>>({})
  const [expandedOverrides, setExpandedOverrides] = useState<Set<string>>(new Set())
  const [gatewayChains, setGatewayChains] = useState<{ chat: string[]; response: string[] }>({ chat: [], response: [] })

  useEffect(() => { loadSyncConfig() }, [])
  // 现代化：下发链名自动来自网关 /api/model-routes（网关加链 → 这里自动显示 → apply 自动下发）
  useEffect(() => {
    fetch('/api/model-routes').then(r => r.json()).then(d => {
      const routes = d?.model_routes
      const chat: string[] = [], response: string[] = []
      if (routes && typeof routes === 'object') {
        for (const [name, cfg] of Object.entries(routes)) {
          const p = (cfg as any)?.protocol ?? 'chat'
          ;(p === 'response' ? response : chat).push(name)
        }
      }
      setGatewayChains({ chat, response })
    }).catch(() => setGatewayChains({ chat: [], response: [] }))
  }, [])

  async function loadSyncConfig() {
    try {
      const res = await fetch('/api/sync/config')
      const data = await res.json().catch(() => ({}))
      if (!res.ok || data?.ok === false) {
        setHosts(EMPTY_CONFIG.hosts); setInstances(EMPTY_CONFIG.instances); setAgentConfig(EMPTY_CONFIG.agentConfig)
        return
      }
      // 后端把整份 YAML 解析后放在 data.config 里；字符串兜底仅支持 JSON 文本
      let config = data?.config
      if (typeof config === 'string') {
        try { config = JSON.parse(config) } catch { config = {} }
      }
      const mapped = mapConfig(config)
      setHosts(mapped.hosts)
      setInstances(mapped.instances)
      setAgentConfig(mapped.agentConfig)
    } catch {
      // 拉取失败：真实空态，绝不塞示例主机/实例
      setHosts(EMPTY_CONFIG.hosts)
      setInstances(EMPTY_CONFIG.instances)
      setAgentConfig(EMPTY_CONFIG.agentConfig)
    }
  }

  function addLog(text: string) { setLogs(l => [...l, `${new Date().toLocaleTimeString('zh-CN')} ${text}`]) }

  // Hosts 操作
  function addHost() {
    setHosts([...hosts, { name: '', host: '', port: 22, user: 'root', auth_type: 'key', key_path: '~/.ssh/id_ed25519', password: '', ssh_alias: '', platform: 'unix', notes: '' }])
  }
  function removeHost(idx: number) { setHosts(hosts.filter((_, i) => i !== idx)) }
  function updateHost(idx: number, field: keyof Host, value: any) {
    const h = [...hosts]; h[idx] = { ...h[idx], [field]: value }; setHosts(h)
  }
  function toggleHost(idx: number) {
    const s = new Set(expandedHosts); s.has(idx) ? s.delete(idx) : s.add(idx); setExpandedHosts(s)
  }

  // Instances 操作
  function toggleAdapter(adapter: string) {
    const s = new Set(expandedAdapters); s.has(adapter) ? s.delete(adapter) : s.add(adapter); setExpandedAdapters(s)
  }
  function addInstance(adapter: string) {
    setInstances({ ...instances, [adapter]: [...(instances[adapter] || []), { name: '', host: '', path: '' }] })
  }
  function removeInstance(adapter: string, idx: number) {
    setInstances({ ...instances, [adapter]: instances[adapter].filter((_, i) => i !== idx) })
  }
  function updateInstance(adapter: string, idx: number, field: keyof AdapterInstance, value: string) {
    const ni = { ...instances }; ni[adapter][idx] = { ...ni[adapter][idx], [field]: value }; setInstances(ni)
  }

  async function checkDiff() {
    setBusy(true); addLog('检查 diff...')
    try {
      const res = await fetch('/api/sync/diff', { method: 'POST' })
      const data = await res.json().catch(() => ({}))
      if (!res.ok || data?.ok === false) {
        addLog(`⚠ diff 失败：${data?.error || res.status + ' ' + res.statusText}`)
      } else {
        addLog('✓ diff 检查完成（后端返回 ok）')
      }
    } catch (e: any) {
      addLog(`⚠ diff 请求失败：${e?.message || e}`)
    } finally { setBusy(false) }
  }

  /** 下发始终走真实 POST /api/apply，日志/提示只展示后端实际返回，不伪造成功 */
  async function applyConfig(label: string, body: Record<string, unknown>) {
    setBusy(true); addLog(`${label}：POST /api/apply`)
    try {
      const res = await fetch('/api/apply', {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
      })
      const data = await res.json().catch(() => ({}))
      if (!res.ok || data?.ok === false) {
        const error = data?.error || data?.result?.error || `${res.status} ${res.statusText}`
        addLog(`⚠ ${label}失败：${error}`)
        toast(`${label}失败：${error}`)
      } else {
        const detail = data?.result !== undefined ? `（后端返回 ${JSON.stringify(data.result)}）` : '（后端返回成功）'
        addLog(`✓ /api/apply 成功${detail}`)
        toast(`${label}：后端返回成功`)
      }
    } catch (e: any) {
      const error = e?.message || String(e)
      addLog(`⚠ ${label}请求失败：${error}`)
      toast(`${label}失败：${error}`)
    } finally { setBusy(false) }
  }

  async function syncAll() { await applyConfig('全部同步', {}) }

  async function syncAdapter(adapter: string) { await applyConfig(`同步 ${adapter}`, { adapter }) }

  function updateAgentConfig(field: keyof AgentGlobalConfig, value: any) {
    setAgentConfig(c => ({ ...c, [field]: value }))
  }

  function toggleOverride(adapter: string) {
    const s = new Set(expandedOverrides); s.has(adapter) ? s.delete(adapter) : s.add(adapter); setExpandedOverrides(s)
  }
  function updateOverride(adapter: string, field: keyof AdapterOverride, value: any) {
    setOverrides(o => ({ ...o, [adapter]: { ...o[adapter], [field]: value } }))
  }
  function enableOverride(adapter: string) {
    setOverrides(o => ({ ...o, [adapter]: { ...(o[adapter] || defaultOverride()), enabled: true } }))
  }
  function disableOverride(adapter: string) {
    setOverrides(o => ({ ...o, [adapter]: { ...o[adapter], enabled: false } }))
  }
  function setOverrideIf(adapter: string, field: keyof AdapterOverride, value: any) {
    if (value === '' || value === undefined || value === null) {
      const o = { ...overrides[adapter]! }; delete (o as any)[field]; setOverrides(ov => ({ ...ov, [adapter]: o }))
    } else {
      updateOverride(adapter, field, value)
    }
  }

  const overriddenCount = Object.values(overrides).filter(o => o.enabled).length

  const totalInstances = Object.values(instances).reduce((s, a) => s + a.length, 0)

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      {/* 现代化：下发链名来自网关，按协议分两个 provider，不混用 */}
      <div className="flex flex-wrap items-center gap-2 rounded-xl border border-gray-200 bg-white px-4 py-3 text-sm dark:border-gray-700 dark:bg-gray-800">
        <Network className="h-4 w-4 text-teal-500" />
        <span className="text-gray-500">下发模型（自动取网关命名链）：</span>
        <span className="text-xs text-gray-400">chat → myapi：</span>
        {gatewayChains.chat.length ? gatewayChains.chat.map(name => (
          <span key={name} className="rounded bg-teal-50 px-2 py-0.5 font-mono text-xs text-teal-700 dark:bg-teal-900/30 dark:text-teal-300">{name}</span>
        )) : <span className="text-xs text-gray-400">无</span>}
        <span className="ml-2 text-xs text-gray-400">response → myapi-response：</span>
        {gatewayChains.response.length ? gatewayChains.response.map(name => (
          <span key={name} className="rounded bg-blue-50 px-2 py-0.5 font-mono text-xs text-blue-700 dark:bg-blue-900/30 dark:text-blue-300">{name}</span>
        )) : <span className="text-xs text-gray-400">无</span>}
      </div>

      {/* 顶部操作 */}
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">配置下发</h2>
          <p className="text-sm text-gray-500">{hosts.length} 台主机 · {totalInstances} 个实例</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <button onClick={checkDiff} disabled={busy} className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700 disabled:opacity-50">
            <Diff className="h-4 w-4" />检查 Diff
          </button>
          <button onClick={syncAll} disabled={busy} className="flex items-center gap-1.5 rounded-lg bg-gray-900 px-3 py-1.5 text-sm text-white bg-gray-900 disabled:opacity-50">
            <Play className="h-4 w-4" />全部同步
          </button>
        </div>
      </div>

      {/* Hosts 管理 */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <div className="mb-4 flex items-center justify-between">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Server className="h-4 w-4" />主机列表</h3>
          <button onClick={addHost} className="flex items-center gap-1 text-xs text-gray-900 dark:text-white text-gray-900 dark:text-white"><Plus className="h-3 w-3" />添加主机</button>
        </div>
        <div className="space-y-2">
          {hosts.map((h, idx) => (
            <div key={idx} className="rounded-lg border border-gray-200 dark:border-gray-700">
              <div className="flex items-center gap-3 p-3">
                <button onClick={() => toggleHost(idx)} className="text-gray-400">
                  {expandedHosts.has(idx) ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
                </button>
                <input value={h.name} onChange={e => updateHost(idx, 'name', e.target.value)} placeholder="主机名"
                  className="w-32 bg-transparent font-semibold outline-none" />
                <span className="flex items-center gap-1 text-xs text-gray-400"><Network className="h-3 w-3" />{h.host || '未设置'}</span>
                <span className="flex items-center gap-1 text-xs text-gray-400">
                  {h.auth_type === 'key' ? <Key className="h-3 w-3" /> : <Lock className="h-3 w-3" />}
                  {h.auth_type === 'key' ? '密钥' : '密码'}
                </span>
                <span className="rounded bg-gray-100 px-1.5 py-0.5 text-xs text-gray-500 dark:bg-gray-700">{h.platform}</span>
                <div className="flex-1" />
                <button onClick={() => removeHost(idx)} className="text-red-500 hover:text-red-700"><Trash2 className="h-4 w-4" /></button>
              </div>
              {expandedHosts.has(idx) && (
                <div className="border-t border-gray-200 p-4 dark:border-gray-700">
                  <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
                    <div><label className="mb-1 block text-xs text-gray-500">主机名</label>
                      <input value={h.name} onChange={e => updateHost(idx, 'name', e.target.value)} className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    <div><label className="mb-1 flex items-center gap-1 text-xs text-gray-500"><Network className="h-3 w-3" />IP / Hostname</label>
                      <input value={h.host} onChange={e => updateHost(idx, 'host', e.target.value)} placeholder="192.168.1.100" className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    <div><label className="mb-1 block text-xs text-gray-500">SSH 端口</label>
                      <input type="number" value={h.port} onChange={e => updateHost(idx, 'port', parseInt(e.target.value) || 22)} className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    <div><label className="mb-1 block text-xs text-gray-500">用户名</label>
                      <input value={h.user} onChange={e => updateHost(idx, 'user', e.target.value)} placeholder="root" className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    <div><label className="mb-1 block text-xs text-gray-500">认证方式</label>
                      <select value={h.auth_type} onChange={e => updateHost(idx, 'auth_type', e.target.value)}
                        className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
                        <option value="key">SSH 密钥</option>
                        <option value="password">密码</option>
                      </select></div>
                    {h.auth_type === 'key' ? (
                      <div className="sm:col-span-2"><label className="mb-1 flex items-center gap-1 text-xs text-gray-500"><Key className="h-3 w-3" />SSH 密钥路径</label>
                        <input value={h.key_path} onChange={e => updateHost(idx, 'key_path', e.target.value)} placeholder="~/.ssh/id_ed25519"
                          className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    ) : (
                      <div className="sm:col-span-2"><label className="mb-1 flex items-center gap-1 text-xs text-gray-500"><Lock className="h-3 w-3" />密码</label>
                        <input type="password" value={h.password} onChange={e => updateHost(idx, 'password', e.target.value)} className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    )}
                    <div><label className="mb-1 block text-xs text-gray-500">SSH 别名（~/.ssh/config）</label>
                      <input value={h.ssh_alias} onChange={e => updateHost(idx, 'ssh_alias', e.target.value)} placeholder="如 win11"
                        className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                    <div><label className="mb-1 block text-xs text-gray-500">平台</label>
                      <select value={h.platform} onChange={e => updateHost(idx, 'platform', e.target.value)}
                        className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
                        <option value="unix">Linux / Unix</option>
                        <option value="win">Windows</option>
                        <option value="macos">macOS</option>
                      </select></div>
                    <div className="sm:col-span-2 lg:col-span-4"><label className="mb-1 flex items-center gap-1 text-xs text-gray-500"><StickyNote className="h-3 w-3" />备注</label>
                      <input value={h.notes} onChange={e => updateHost(idx, 'notes', e.target.value)} placeholder="备注..."
                        className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
                  </div>
                </div>
              )}
            </div>
          ))}
        </div>
      </div>

      {/* 全局 Agent 配置（默认值，单点覆盖在下方各 Adapter）*/}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <div className="mb-1 flex items-center justify-between">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Settings className="h-4 w-4" />全局 Agent 配置（默认值）</h3>
          <button onClick={() => setAgentConfig(DEFAULT_AGENT_CONFIG)} className="text-xs text-gray-400 hover:text-gray-800 dark:text-gray-100">重置</button>
        </div>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <div><label className="mb-1 block text-xs text-gray-500">全局上下文窗口</label>
            <input type="number" value={agentConfig.context_window} onChange={e => updateAgentConfig('context_window', parseInt(e.target.value) || 0)}
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
          <div><label className="mb-1 block text-xs text-gray-500">全局最大输出</label>
            <input type="number" value={agentConfig.max_tokens} onChange={e => updateAgentConfig('max_tokens', parseInt(e.target.value) || 0)}
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
          <div><label className="mb-1 block text-xs text-gray-500">思考模型（默认）</label>
            <select value={agentConfig.reasoning ? 'true' : 'false'} onChange={e => updateAgentConfig('reasoning', e.target.value === 'true')}
              className="w-full rounded border border-gray-300 px-2 py-1 text-xs dark:border-gray-600 dark:bg-gray-700">
              <option value="false">否</option><option value="true">是</option>
            </select></div>
          <div><label className="mb-1 block text-xs text-gray-500">默认输入模式（逗号分隔）</label>
            <input value={agentConfig.default_input_modes.join(', ')} onChange={e => updateAgentConfig('default_input_modes', e.target.value.split(',').map(s => s.trim()).filter(Boolean))} placeholder="text"
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
          <div><label className="mb-1 block text-xs text-gray-500">识图模型通配（逗号分隔）</label>
            <input value={agentConfig.image_models.join(', ')} onChange={e => updateAgentConfig('image_models', e.target.value.split(',').map(s => s.trim()).filter(Boolean))} placeholder="* 或 sensenova-*"
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
          <div><label className="mb-1 block text-xs text-gray-500">模型白名单（逗号，空=全部）</label>
            <input value={agentConfig.include_models.join(', ')} onChange={e => updateAgentConfig('include_models', e.target.value.split(',').map(s => s.trim()).filter(Boolean))} placeholder="留空 = 全部"
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
          <div><label className="mb-1 block text-xs text-gray-500">模型黑名单（逗号）</label>
            <input value={agentConfig.exclude_models.join(', ')} onChange={e => updateAgentConfig('exclude_models', e.target.value.split(',').map(s => s.trim()).filter(Boolean))} placeholder="如 *.preview"
              className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
        </div>
      </div>

      {/* Adapter Instances */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <h3 className="mb-4 flex items-center gap-2 text-sm font-semibold"><FolderOpen className="h-4 w-4" />Adapter 实例</h3>
        <div className="space-y-2">
          {ADAPTERS.map(adapter => {
            const insts = instances[adapter] || []
            const expanded = expandedAdapters.has(adapter)
            return (
              <div key={adapter} className="rounded-lg border border-gray-200 dark:border-gray-700">
                <button onClick={() => toggleAdapter(adapter)} className="flex w-full items-center gap-2 px-4 py-2 text-left text-sm font-medium">
                  {expanded ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
                  <span>{adapter}</span>
                  <span className="ml-auto text-xs text-gray-400">{insts.length} 台</span>
                  <button onClick={e => { e.stopPropagation(); syncAdapter(adapter) }}
                    className="ml-2 rounded bg-gray-100 px-2 py-0.5 text-xs text-gray-900 dark:text-white bg-gray-100 dark:bg-gray-800/30">同步</button>
                </button>
                {expanded && (
                  <div className="border-t border-gray-200 p-3 dark:border-gray-700">
                    <table className="w-full text-left text-sm">
                      <thead><tr className="border-b border-gray-100 dark:border-gray-800">
                        <th className="pb-2 font-medium text-gray-500">名称</th>
                        <th className="pb-2 font-medium text-gray-500">主机</th>
                        <th className="pb-2 font-medium text-gray-500">路径</th>
                        <th className="pb-2 w-10"></th>
                      </tr></thead>
                      <tbody>{insts.map((inst, idx) => (
                        <tr key={idx}>
                          <td className="py-1 pr-2"><input value={inst.name} onChange={e => updateInstance(adapter, idx, 'name', e.target.value)} placeholder="实例名" className="w-full rounded border border-gray-300 px-2 py-1 dark:border-gray-600 dark:bg-gray-700" /></td>
                          <td className="py-1 pr-2"><select value={inst.host} onChange={e => updateInstance(adapter, idx, 'host', e.target.value)} className="w-full rounded border border-gray-300 px-2 py-1 dark:border-gray-600 dark:bg-gray-700">
                            <option value="">选择主机</option>{hosts.map(h => <option key={h.name} value={h.name}>{h.name}</option>)}</select></td>
                          <td className="py-1 pr-2"><input value={inst.path} onChange={e => updateInstance(adapter, idx, 'path', e.target.value)} placeholder="~/path/to/config" className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></td>
                          <td className="py-1"><button onClick={() => removeInstance(adapter, idx)} className="text-red-500 hover:text-red-700"><Trash2 className="h-3 w-3" /></button></td>
                        </tr>
                      ))}</tbody>
                    </table>
                    <button onClick={() => addInstance(adapter)} className="mt-2 flex items-center gap-1 text-xs text-gray-900 dark:text-white text-gray-900 dark:text-white"><Plus className="h-3 w-3" />添加实例</button>

                    {/* 单点覆盖（可选，不填=用全局默认）*/}
                    <div className="mt-3 rounded-lg border border-dashed border-gray-300 dark:border-gray-600">
                      <div className="flex items-center gap-2 px-3 py-2">
                        <button onClick={() => toggleOverride(adapter)} className="text-gray-400">
                          {expandedOverrides.has(adapter) ? <ChevronDown className="h-4 w-4" /> : <ChevronRight className="h-4 w-4" />}
                        </button>
                        <span className="text-xs font-medium text-gray-500">单点覆盖</span>
                        <span className="text-[10px] text-gray-400">不填=用全局默认</span>
                        <label className="ml-auto flex items-center gap-1 text-xs text-gray-500">
                          <input type="checkbox" checked={overrides[adapter]?.enabled || false}
                            onChange={e => e.target.checked ? enableOverride(adapter) : disableOverride(adapter)} />
                          启用
                        </label>
                      </div>
                      {expandedOverrides.has(adapter) && (
                        <div className="border-t border-gray-100 p-3 dark:border-gray-800">
                          {!overrides[adapter]?.enabled ? (
                            <p className="text-xs text-gray-400">未启用——此工具使用全局默认值。勾选「启用」后自定义。</p>
                          ) : (
                            <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
                              <div><label className="mb-1 block text-xs text-gray-500">上下文窗口（覆盖）</label>
                                <input type="number" placeholder={`全局 ${agentConfig.context_window}`}
                                  value={overrides[adapter]?.context_window ?? ''}
                                  onChange={e => setOverrideIf(adapter, 'context_window', e.target.value === '' ? '' : parseInt(e.target.value) || 0)}
                                  className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
                              <div><label className="mb-1 block text-xs text-gray-500">最大输出（覆盖）</label>
                                <input type="number" placeholder={`全局 ${agentConfig.max_tokens}`}
                                  value={overrides[adapter]?.max_tokens ?? ''}
                                  onChange={e => setOverrideIf(adapter, 'max_tokens', e.target.value === '' ? '' : parseInt(e.target.value) || 0)}
                                  className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
                              <div><label className="mb-1 block text-xs text-gray-500">思考模型（覆盖）</label>
                                <select
                                  value={overrides[adapter]?.reasoning !== undefined ? (overrides[adapter].reasoning ? 'true' : 'false') : ''}
                                  onChange={e => setOverrideIf(adapter, 'reasoning', e.target.value === '' ? '' : e.target.value === 'true')}
                                  className="w-full rounded border border-gray-300 px-2 py-1 text-xs dark:border-gray-600 dark:bg-gray-700">
                                  <option value="">用全局</option>
                                  <option value="false">否</option><option value="true">是</option>
                                </select></div>
                              <div><label className="mb-1 block text-xs text-gray-500">输入模式（覆盖）</label>
                                <input placeholder={`全局 ${agentConfig.default_input_modes.join('/')}`}
                                  value={(overrides[adapter]?.default_input_modes || []).join(', ')}
                                  onChange={e => setOverrideIf(adapter, 'default_input_modes', e.target.value.split(',').map(s => s.trim()).filter(Boolean))}
                                  className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
                              {adapter === 'codex' && (
                                <div><label className="mb-1 block text-xs text-gray-500">自动压缩阈值（Codex 专属）</label>
                                  <input type="number" placeholder="如 200000"
                                    value={overrides[adapter]?.auto_compact_token_limit ?? ''}
                                    onChange={e => setOverrideIf(adapter, 'auto_compact_token_limit', e.target.value === '' ? '' : parseInt(e.target.value) || 0)}
                                    className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
                              )}
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>
            )
          })}
        </div>
      </div>

      {/* 同步日志 */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <div className="flex items-center justify-between border-b border-gray-200 px-4 py-2 dark:border-gray-700">
          <span className="text-sm font-medium">同步日志</span>
          <button onClick={() => setLogs([])} className="text-xs text-gray-400 hover:text-gray-800 dark:text-gray-100">清空</button>
        </div>
        <div className="max-h-40 overflow-auto p-4 font-mono text-xs">
          {logs.length === 0 ? <span className="text-gray-400">— 选择上方功能执行</span> : logs.map((log, i) => <div key={i}>{log}</div>)}
        </div>
      </div>

      <StatusBar busy={busy} onClear={() => setLogs([])} />
    </div>
  )
}
