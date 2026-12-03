import { useEffect, useState } from 'react'
import { Save, RotateCcw, Plus, Trash2 } from 'lucide-react'
import { postJSON, api } from '@/lib/api'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'
import type { RuntimeSetting } from '@/lib/types'

interface Model {
  name: string
  alias?: string
  weight: number
}

interface Provider {
  name: string
  base_url: string
  api_key: string
  models: Model[]
}

interface GatewayConfig {
  // 网关配置
  providers: Provider[]
  routing: {
    strategy: 'latency-based' | 'round-robin'
    session_affinity: boolean
    passthrough_headers: boolean
  }
}

export default function Config() {
  const [config, setConfig] = useState<GatewayConfig | null>(null)
  const [loaded, setLoaded] = useState(false)
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    loadConfig()
  }, [])

  async function loadConfig() {
    setLoaded(false)
    try {
      const res = await fetch('/api/config')
      const data = await res.json()
      // 没有 data.config（或结构不完整）就保持 null，绝不塞内置假配置
      const cfg = data.config
      setConfig(cfg && Array.isArray(cfg.providers) && cfg.routing ? cfg : null)
    } catch {
      setConfig(null)
    } finally {
      setLoaded(true)
    }
  }

  async function saveConfig() {
    setBusy(true)
    try {
      await postJSON('/api/config', { config: config! })
      toast('配置已保存')
    } catch (e) {
      toast('保存失败')
    } finally {
      setBusy(false)
    }
  }

  function updateProvider(idx: number, field: keyof Provider, value: any) {
    const providers = [...config!.providers]
    providers[idx] = { ...providers[idx], [field]: value }
    setConfig({ ...config!, providers })
  }

  function addProvider() {
    setConfig({
      ...config!,
      providers: [...config!.providers, { name: '', base_url: '', api_key: '', models: [] }],
    })
  }

  function removeProvider(idx: number) {
    setConfig({ ...config!, providers: config!.providers.filter((_, i) => i !== idx) })
  }

  // 加载中显示 loading 空态；加载完成仍无配置（失败/空响应）显示诚实空态
  if (!config) return (
    <div className={loaded ? 'text-gray-500' : 'animate-pulse text-gray-500'}>
      {loaded ? '未加载到配置' : '加载中…'}
    </div>
  )

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      <div className="sticky top-0 z-20 border-b border-gray-200/60 bg-gray-50 py-3 dark:border-gray-700/60 dark:bg-gray-900">
        <h2 className="text-lg font-semibold">配置</h2>
        <p className="text-sm text-gray-500">gateway.yaml 的可视化编辑：Provider、路由与代理池</p>
      </div>
      {/* 网关配置：Provider */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <div className="mb-4 flex items-center justify-between">
          <h3 className="text-sm font-semibold">Provider 管理</h3>
          <button onClick={addProvider} className="flex items-center gap-1 rounded-lg bg-teal-blue px-3 py-1.5 text-xs text-white hover:bg-teal-blue">
            <Plus className="h-3 w-3" />添加
          </button>
        </div>
        <div className="space-y-4">
          {config.providers.map((p, idx) => (
            <div key={idx} className="rounded-lg border border-gray-200 p-4 dark:border-gray-700">
              <div className="mb-3 flex items-center justify-between">
                <input
                  value={p.name}
                  onChange={e => updateProvider(idx, 'name', e.target.value)}
                  placeholder="Provider 名称"
                  className="bg-transparent font-semibold outline-none"
                />
                <button onClick={() => removeProvider(idx)} className="text-xs text-red-500 hover:text-red-700">
                  <Trash2 className="h-4 w-4" />
                </button>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div>
                  <label className="mb-1 block text-xs text-gray-500">Base URL</label>
                  <input
                    value={p.base_url}
                    onChange={e => updateProvider(idx, 'base_url', e.target.value)}
                    className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700"
                  />
                </div>
                <div>
                  <label className="mb-1 block text-xs text-gray-500">API Key</label>
                  <input
                    value={p.api_key}
                    onChange={e => updateProvider(idx, 'api_key', e.target.value)}
                    type="password"
                    className="w-full rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700"
                  />
                </div>
              </div>
              <div className="mt-3">
                <label className="mb-1 block text-xs text-gray-500">Models</label>
                {p.models.map((m, mi) => (
                  <div key={mi} className="mb-1 flex gap-2 text-sm">
                    <input value={m.name} readOnly className="flex-1 rounded border border-gray-200 px-2 py-1 dark:border-gray-700 dark:bg-gray-800" />
                    <input value={m.alias || ''} placeholder="alias" readOnly className="w-40 rounded border border-gray-200 px-2 py-1 dark:border-gray-700 dark:bg-gray-800" />
                    <input value={m.weight} readOnly className="w-16 rounded border border-gray-200 px-2 py-1 dark:border-gray-700 dark:bg-gray-800" />
                  </div>
                ))}
              </div>
            </div>
          ))}
        </div>
      </div>

      {/* 网关配置：路由策略 */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <h3 className="mb-4 text-sm font-semibold">路由策略</h3>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
          <div>
            <label className="mb-1 block text-xs text-gray-500">策略</label>
            <select
              value={config.routing.strategy}
              onChange={e => setConfig({ ...config, routing: { ...config.routing, strategy: e.target.value as any } })}
              className="w-full rounded border border-gray-300 px-3 py-2 text-sm dark:border-gray-600 dark:bg-gray-700"
            >
              <option value="latency-based">延迟优先</option>
              <option value="round-robin">轮询</option>
            </select>
          </div>
          <div>
            <label className="mb-1 block text-xs text-gray-500">会话粘性</label>
            <select
              value={config.routing.session_affinity ? 'true' : 'false'}
              onChange={e => setConfig({ ...config, routing: { ...config.routing, session_affinity: e.target.value === 'true' } })}
              className="w-full rounded border border-gray-300 px-3 py-2 text-sm dark:border-gray-600 dark:bg-gray-700"
            >
              <option value="true">开启</option>
              <option value="false">关闭</option>
            </select>
          </div>
          <div>
            <label className="mb-1 block text-xs text-gray-500">透传 Headers</label>
            <select
              value={config.routing.passthrough_headers ? 'true' : 'false'}
              onChange={e => setConfig({ ...config, routing: { ...config.routing, passthrough_headers: e.target.value === 'true' } })}
              className="w-full rounded border border-gray-300 px-3 py-2 text-sm dark:border-gray-600 dark:bg-gray-700"
            >
              <option value="true">开启</option>
              <option value="false">关闭</option>
            </select>
          </div>
        </div>
      </div>

      {/* 运行时配置（DB settings，与 YAML 分离；学 sub2api 双层） */}
      <RuntimeSettings />

      {/* 操作按钮 */}
      <div className="flex gap-2">
        <button
          onClick={saveConfig}
          disabled={busy}
          className="flex items-center gap-1.5 rounded-lg bg-teal-blue px-4 py-2 text-sm text-white hover:bg-teal-blue disabled:opacity-50"
        >
          <Save className="h-4 w-4" />
          保存配置
        </button>
        <button
          onClick={loadConfig}
          className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-4 py-2 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700"
        >
          <RotateCcw className="h-4 w-4" />
          重载
        </button>
      </div>

      <StatusBar busy={busy} />
    </div>
  )
}

/** 运行时配置分区（DB settings，改完重启网关生效）。
 * 与上面的 YAML 网关配置分离：YAML=启动必需，DB=运行时旋钮。 */
function RuntimeSettings() {
  const [items, setItems] = useState<RuntimeSetting[]>([])
  const [edits, setEdits] = useState<Record<string, string>>({})
  const [saving, setSaving] = useState(false)

  useEffect(() => { load() }, [])

  async function load() {
    try {
      const data = await api.getSettings()
      setItems(data.items || [])
      setEdits({})
    } catch {
      setItems([])
    }
  }

  async function saveOne(key: string) {
    const value = edits[key]!
    setSaving(true)
    try {
      const res = await api.setSetting(key, value)
      if (!res.ok) throw new Error(res.error || '保存失败')
      toast('已保存，重启网关后生效')
      await load()
    } catch (e) {
      toast('保存失败：' + (e instanceof Error ? e.message : String(e)))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
      <div className="mb-1 flex items-center gap-2">
        <h3 className="text-sm font-semibold">运行时参数</h3>
        <span className="rounded bg-teal-blue px-1.5 py-0.5 text-[10px] text-teal-blue dark:bg-teal-blue/30 dark:text-teal-blue">DB</span>
      </div>
      <p className="mb-4 text-xs text-gray-400">存于 runtime.db，与 gateway.yaml 分离；改完重启网关生效。留空=用默认值。</p>
      <div className="space-y-3">
        {items.map(it => (
          <div key={it.key} className="flex items-end gap-2">
            <div className="w-40 shrink-0">
              <label className="mb-1 block text-xs text-gray-500">{it.label}</label>
              <div className="font-mono text-[10px] text-gray-400">{it.key}</div>
            </div>
            <input
              value={edits[it.key] ?? it.value}
              onChange={e => setEdits(prev => ({ ...prev, [it.key]: e.target.value }))}
              className="w-32 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700"
            />
            <button
              onClick={() => saveOne(it.key)}
              disabled={saving || (edits[it.key] ?? it.value) === it.value}
              className="rounded-lg border border-gray-300 px-3 py-1 text-xs hover:bg-gray-50 disabled:opacity-40 dark:border-gray-600 dark:hover:bg-gray-700"
            >
              保存
            </button>
            <span className="text-xs text-gray-400">{it.desc}</span>
          </div>
        ))}
        {items.length === 0 && <div className="text-xs text-gray-400">未加载到运行时参数（网关可能未启动）</div>}
      </div>
    </div>
  )
}
