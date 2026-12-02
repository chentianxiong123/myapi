import { useEffect, useState } from 'react'
import {
  Save, Shuffle, Clock, ShieldAlert, Timer, ListOrdered, Zap, RotateCcw,
  Activity, ChevronDown, Settings2,
} from 'lucide-react'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'
import { postJSON } from '@/lib/api'
import type { RoutingConfig, CircuitState } from '@/lib/types'
import {
  ROUTING_STRATEGIES, STICKY_GRANULARITIES, WHEN_ALL_UNHEALTHY_OPTIONS, DEFAULT_ROUTING_CONFIG,
} from '@/lib/types'

interface ModelRouteProfile {
  public_models: string[]
  strategy: 'fallback' | 'round_robin' | 'scored_failover'
  priority_mode?: 'strict' | 'bounded'
  max_attempts: number
  sticky_requests: number
  candidates: Array<{ model: string; priority: number; cost_per_1m_input?: number | null; cost_per_1m_output?: number | null }>
  requirements: { capabilities: string[]; min_context_window: number }
  scoring: { min_samples: number; window: number; reorder_interval_seconds: number; hysteresis: number; ttft_weight?: number; output_speed_weight?: number; cost_weight?: number; degeneration_penalty?: number; promotion_hysteresis?: number }
  probe?: { enabled?: boolean; interval_seconds?: number; max_tokens?: number; timeout_seconds?: number }
}
interface ModelRouteHealth { model: string; priority: number; samples: number; success_rate: number | null; avg_ttft_ms: number | null; degeneration_count: number; score: number | null; minimum_samples: number }
interface ModelRouteStatus { name: string; strategy: string; candidates: ModelRouteHealth[] }

// 运行态熔断器统计（学 cc-switch CircuitBreakerStats）
interface CircuitStats {
  channel: string
  state: CircuitState
  consecutiveFailures: number
  consecutiveSuccesses: number
  totalRequests: number
  failedRequests: number
}

// 实时路由决策（开箱即用：看它怎么自动路由）
interface RoutingDecision {
  time: string
  model: string
  channel: string
  reason: string
  ttft_ms: number
  status: 'ok' | 'error'
}

export default function Routing() {
  const [config, setConfig] = useState<RoutingConfig>(DEFAULT_ROUTING_CONFIG)
  const [stats, setStats] = useState<CircuitStats[]>([])
  const [decisions, setDecisions] = useState<RoutingDecision[]>([])
  const [busy, setBusy] = useState(false)
  const [loaded, setLoaded] = useState(false)
  const [showAdvanced, setShowAdvanced] = useState(false)
  const [usingDefault, setUsingDefault] = useState(false)
  const [modelRoutes, setModelRoutes] = useState<Record<string, ModelRouteProfile>>({})
  const [routeStatus, setRouteStatus] = useState<ModelRouteStatus[]>([])
  const [newRouteName, setNewRouteName] = useState('')

  useEffect(() => { load(); const timer = window.setInterval(loadRouteStatus, 10000); return () => window.clearInterval(timer) }, [])

  async function load() {
    try {
      const [res, routesRes] = await Promise.all([fetch('/api/routing'), fetch('/api/model-routes')])
      const data = await res.json()
      const routeData = await routesRes.json()
      setModelRoutes(routeData?.model_routes && typeof routeData.model_routes === 'object' ? routeData.model_routes : {})
      await loadRouteStatus()
      const r = data?.routing
      // 后端可能返回 [] / null / 缺字段的残缺对象；只有结构完整才采纳，否则用默认值并诚实标注
      const valid = r && !Array.isArray(r) && typeof r === 'object'
        && r.auto_mode && r.sticky && r.circuit_breaker && r.timeout
      setConfig(valid ? { ...DEFAULT_ROUTING_CONFIG, ...r } : DEFAULT_ROUTING_CONFIG)
      setUsingDefault(!valid)
    } catch {
      setConfig(DEFAULT_ROUTING_CONFIG)
      setUsingDefault(true)
    } finally {
      // 后端暂无熔断统计/决策流端点，不注入假数据；保持空态
      setLoaded(true)
    }
  }

  async function loadRouteStatus() {
    try {
      const response = await fetch('/api/model-routes/status')
      const data = await response.json()
      if (data?.ok && Array.isArray(data.profiles)) setRouteStatus(data.profiles)
      if (Array.isArray(data?.decisions)) setDecisions(data.decisions)
    } catch { /* status remains at last successful refresh */ }
  }

  function update<K extends keyof RoutingConfig>(field: K, value: RoutingConfig[K]) {
    setConfig({ ...config, [field]: value })
  }
  function updateNested<K extends keyof RoutingConfig>(field: K, key: string, value: any) {
    setConfig({ ...config, [field]: { ...(config[field] as any), [key]: value } })
  }

  function updateProfile(name: string, patch: Partial<ModelRouteProfile>) {
    setModelRoutes(current => ({ ...current, [name]: { ...current[name], ...patch } }))
  }
  function updateCandidate(name: string, index: number, patch: Partial<ModelRouteProfile['candidates'][number]>) {
    const profile = modelRoutes[name]
    if (!profile) return
    const candidates = profile.candidates.map((candidate, i) => i === index ? { ...candidate, ...patch } : candidate)
    updateProfile(name, { candidates })
  }
  function moveCandidate(name: string, index: number, offset: number) {
    const profile = modelRoutes[name]
    const target = index + offset
    if (!profile || target < 0 || target >= profile.candidates.length) return
    const candidates = [...profile.candidates]
    ;[candidates[index], candidates[target]] = [candidates[target], candidates[index]]
    updateProfile(name, { candidates })
  }
  function addRoute() {
    const name = newRouteName.trim()
    if (!name || modelRoutes[name]) { toast('链路名称不能为空或重复'); return }
    setModelRoutes(current => ({ ...current, [name]: {
      public_models: [], strategy: 'fallback', max_attempts: 0, sticky_requests: 1, candidates: [],
      requirements: { capabilities: [], min_context_window: 0 },
      scoring: { min_samples: 3, window: 20, reorder_interval_seconds: 60, hysteresis: 0.1 },
    } }))
    setNewRouteName('')
  }

  async function save() {
    setBusy(true)
    try {
      await postJSON('/api/routing', { routing: config })
      await postJSON('/api/model-routes', { model_routes: modelRoutes })
      await loadRouteStatus()
      toast('路由策略与模型链已保存')
    } catch (e: any) {
      toast(`保存失败：${e?.message || '网络错误'}`)
    } finally { setBusy(false) }
  }

  function reset() {
    if (!confirm('恢复默认路由策略？')) return
    setConfig(DEFAULT_ROUTING_CONFIG)
    toast('已恢复默认')
  }

  const STATE_STYLE: Record<CircuitState, { label: string; cls: string }> = {
    closed: { label: '正常', cls: 'bg-green-100 text-green-700 dark:bg-green-900/30' },
    open: { label: '熔断中', cls: 'bg-red-100 text-red-700 dark:bg-red-900/30' },
    half_open: { label: '半开试探', cls: 'bg-amber-100 text-amber-700 dark:bg-amber-900/30' },
  }

  if (!loaded) return <div className="animate-pulse text-gray-500">加载中…</div>

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      {usingDefault && (
        <div className="rounded-lg border border-amber-200 bg-amber-50 px-4 py-2 text-sm text-amber-800 dark:border-amber-800 dark:bg-amber-900/20 dark:text-amber-300">
          后端未配置路由策略，当前显示的是默认建议值（未保存前不会影响网关）
        </div>
      )}
      {/* 头部 + Auto 开关 */}
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">路由策略</h2>
          <p className="text-sm text-gray-500">
            配完通道就自动路由（延迟感知 + 黏性省 token + 三态熔断），开箱即用
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <label className="flex items-center gap-2 rounded-lg border border-violet-300 bg-violet-50 px-3 py-1.5 text-sm dark:border-violet-700 dark:bg-violet-900/20">
            <input
              type="checkbox" checked={config.auto_mode.enabled}
              onChange={e => updateNested('auto_mode', 'enabled', e.target.checked)}
              className="h-4 w-4"
            />
            <Zap className="h-4 w-4 text-violet-500" />Auto 自动路由
          </label>
          <button onClick={reset} className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700">
            <RotateCcw className="h-4 w-4" />恢复默认
          </button>
          <button onClick={save} disabled={busy} className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3 py-1.5 text-sm text-white hover:bg-blue-700 disabled:opacity-50">
            <Save className="h-4 w-4" />保存
          </button>
        </div>
      </div>

      {/* 用户定义的命名模型链：手工顺序为意图边界，健康评分只在同优先级内调整 */}
      <section className="rounded-xl border border-violet-200 bg-white p-5 dark:border-violet-900 dark:bg-gray-800">
        <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
          <div>
            <h3 className="text-sm font-semibold">命名模型链</h3>
            <p className="mt-1 text-xs text-gray-500">客户端请求链路名；硬能力先过滤，失败沿用户配置顺序转移。动态评分不会跨 priority 调整。</p>
          </div>
          <div className="flex gap-2">
            <input value={newRouteName} onChange={e => setNewRouteName(e.target.value)} placeholder="新链路名，如 coding" className="rounded border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-700" />
            <button onClick={addRoute} className="rounded bg-violet-600 px-3 py-1.5 text-sm text-white hover:bg-violet-700">新建链路</button>
          </div>
        </div>
        {Object.entries(modelRoutes).length === 0 && <p className="rounded bg-gray-50 p-4 text-center text-xs text-gray-500 dark:bg-gray-900">还没有命名链路。新建后添加真实模型名即可；配置不会更改 Provider/Channel 或生产开关。</p>}
        <div className="space-y-4">
          {Object.entries(modelRoutes).map(([name, profile]) => {
            const live = routeStatus.find(route => route.name === name)
            return <div key={name} className="rounded-lg border border-gray-200 p-4 dark:border-gray-700">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <strong className="font-mono text-sm">{name}</strong>
                <button onClick={() => setModelRoutes(current => { const next = { ...current }; delete next[name]; return next })} className="rounded border border-red-200 px-2 py-1 text-xs text-red-600 hover:bg-red-50 dark:border-red-900">删除链路</button>
              </div>
              <div className="grid gap-3 md:grid-cols-3">
                <label className="text-xs text-gray-500">客户端别名（逗号分隔）
                  <input value={profile.public_models.join(', ')} onChange={e => updateProfile(name, { public_models: e.target.value.split(',').map(x => x.trim()).filter(Boolean) })} className="mt-1 w-full rounded border border-gray-300 px-2 py-1.5 text-sm text-gray-900 dark:border-gray-600 dark:bg-gray-700 dark:text-gray-100" placeholder={name} />
                </label>
                <label className="text-xs text-gray-500">执行策略
                  <select value={profile.strategy} onChange={e => updateProfile(name, { strategy: e.target.value as ModelRouteProfile['strategy'] })} className="mt-1 w-full rounded border border-gray-300 px-2 py-1.5 text-sm text-gray-900 dark:border-gray-600 dark:bg-gray-700 dark:text-gray-100">
                    <option value="fallback">固定顺序（fallback）</option><option value="round_robin">轮流使用（round-robin）</option><option value="scored_failover">健康优先（同优先级评分）</option>
                  </select>
                </label>
                {profile.strategy === 'scored_failover' && <label className="text-xs text-gray-500">优先级模式
                  <select value={profile.priority_mode ?? 'strict'} onChange={e => updateProfile(name, { priority_mode: e.target.value as 'strict' | 'bounded' })} className="mt-1 w-full rounded border border-gray-300 px-2 py-1.5 text-sm text-gray-900 dark:border-gray-600 dark:bg-gray-700 dark:text-gray-100">
                    <option value="strict">strict（不越级）</option><option value="bounded">bounded（次一档显著占优可顶替）</option>
                  </select>
                </label>}
                <label className="text-xs text-gray-500">单次最多模型节点（0=整条链）
                  <input type="number" min="0" value={profile.max_attempts} onChange={e => updateProfile(name, { max_attempts: Number(e.target.value) || 0 })} className="mt-1 w-full rounded border border-gray-300 px-2 py-1.5 text-sm text-gray-900 dark:border-gray-600 dark:bg-gray-700 dark:text-gray-100" />
                </label>
              </div>
              <div className="my-3 flex flex-wrap items-center gap-3 text-xs text-gray-500">
                <label>每模型连续使用次数 <input type="number" min="1" value={profile.sticky_requests} onChange={e => updateProfile(name, { sticky_requests: Math.max(1, Number(e.target.value) || 1) })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                <label>最低上下文 token <input type="number" min="0" value={profile.requirements?.min_context_window || 0} onChange={e => updateProfile(name, { requirements: { ...profile.requirements, min_context_window: Number(e.target.value) || 0 } })} className="ml-1 w-24 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                <label>硬能力 <input value={(profile.requirements?.capabilities || []).join(', ')} onChange={e => updateProfile(name, { requirements: { ...profile.requirements, capabilities: e.target.value.split(',').map(x => x.trim()).filter(Boolean) } })} placeholder="vision, thinking" className="ml-1 w-40 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
              </div>
              <div className="space-y-2">
                {profile.candidates.map((candidate, index) => {
                  const metric = live?.candidates.find(row => row.model === candidate.model)
                  return <div key={`${candidate.model}-${index}`} className="grid grid-cols-[auto_1fr_90px_auto] items-center gap-2 rounded bg-gray-50 p-2 dark:bg-gray-900">
                    <div className="flex gap-1"><button title="上移" onClick={() => moveCandidate(name, index, -1)} className="rounded border px-2 py-1 text-xs">↑</button><button title="下移" onClick={() => moveCandidate(name, index, 1)} className="rounded border px-2 py-1 text-xs">↓</button></div>
                    <input value={candidate.model} onChange={e => updateCandidate(name, index, { model: e.target.value })} className="min-w-0 rounded border border-gray-300 px-2 py-1.5 font-mono text-sm dark:border-gray-600 dark:bg-gray-700" placeholder="上游模型名或对外 alias" />
                    <label className="text-[10px] text-gray-500">优先级<input type="number" value={candidate.priority} onChange={e => updateCandidate(name, index, { priority: Number(e.target.value) || 0 })} className="mt-0.5 w-full rounded border px-1.5 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" /></label>
                    <label className="text-[10px] text-gray-500">成本 in/1M<input type="number" step="0.01" value={candidate.cost_per_1m_input ?? ''} onChange={e => updateCandidate(name, index, { cost_per_1m_input: e.target.value === '' ? null : Number(e.target.value) })} className="mt-0.5 w-full rounded border px-1.5 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" placeholder="成本权重>0时" /></label>
                    <label className="text-[10px] text-gray-500">成本 out/1M<input type="number" step="0.01" value={candidate.cost_per_1m_output ?? ''} onChange={e => updateCandidate(name, index, { cost_per_1m_output: e.target.value === '' ? null : Number(e.target.value) })} className="mt-0.5 w-full rounded border px-1.5 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" placeholder="成本权重>0时" /></label>
                    <button onClick={() => updateProfile(name, { candidates: profile.candidates.filter((_, i) => i !== index) })} className="rounded border border-red-200 px-2 py-1 text-xs text-red-600">移除</button>
                    <div className="col-span-4 flex flex-wrap gap-x-4 gap-y-1 pl-1 text-[10px] text-gray-500">
                      {metric?.samples ? <><span>成功率 {metric.success_rate ?? '—'}%</span><span>平均首字 {metric.avg_ttft_ms ?? '—'} ms</span><span>退化 {metric.degeneration_count}</span><span>{metric.score == null ? `样本不足 ${metric.samples}/${metric.minimum_samples}` : `分数 ${metric.score.toFixed(2)}`}</span></> : <span>暂无运行样本（冷启动时维持手动顺序）</span>}
                    </div>
                  </div>
                })}
                <button onClick={() => updateProfile(name, { candidates: [...profile.candidates, { model: '', priority: profile.candidates.length ? Math.min(...profile.candidates.map(c => c.priority)) - 10 : 100 }] })} className="rounded border border-dashed border-gray-400 px-3 py-1.5 text-xs text-gray-600 hover:bg-gray-50 dark:text-gray-300">+ 添加模型节点</button>
              </div>
              {profile.strategy === 'scored_failover' && <div className="mt-2 space-y-2 text-[10px] text-gray-400">
                <p>评分最低样本 {profile.scoring?.min_samples ?? 3}；窗口 {profile.scoring?.window ?? 20}；重排间隔 {profile.scoring?.reorder_interval_seconds ?? 60}s；自动重排只作用于同一优先级。</p>
                <div className="flex flex-wrap gap-3">
                  <label>首字权重 <input type="number" step="0.1" min="0" value={profile.scoring?.ttft_weight ?? 1.0} onChange={e => updateProfile(name, { scoring: { ...profile.scoring, ttft_weight: Number(e.target.value) || 0 } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label>输出速度权重 <input type="number" step="0.1" min="0" value={profile.scoring?.output_speed_weight ?? 0} onChange={e => updateProfile(name, { scoring: { ...profile.scoring, output_speed_weight: Number(e.target.value) || 0 } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label>成本权重 <input type="number" step="0.1" min="0" value={profile.scoring?.cost_weight ?? 0} onChange={e => updateProfile(name, { scoring: { ...profile.scoring, cost_weight: Number(e.target.value) || 0 } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label>退化惩罚 <input type="number" step="1" min="0" value={profile.scoring?.degeneration_penalty ?? 20} onChange={e => updateProfile(name, { scoring: { ...profile.scoring, degeneration_penalty: Number(e.target.value) || 0 } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label>跨级阈值 <input type="number" step="1" min="0" value={profile.scoring?.promotion_hysteresis ?? 5} onChange={e => updateProfile(name, { scoring: { ...profile.scoring, promotion_hysteresis: Number(e.target.value) || 0 } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label>探测周期(s) <input type="number" min="10" value={profile.probe?.interval_seconds ?? 300} onChange={e => updateProfile(name, { probe: { ...(profile.probe || {}), interval_seconds: Math.max(10, Number(e.target.value) || 300) } })} className="ml-1 w-16 rounded border px-1.5 py-1 dark:border-gray-600 dark:bg-gray-700" /></label>
                  <label className="flex items-center">主动探测 <input type="checkbox" checked={profile.probe?.enabled ?? false} onChange={e => updateProfile(name, { probe: { ...(profile.probe || {}), enabled: e.target.checked } })} className="ml-1" /></label>
                </div>
              </div>}
            </div>
          })}
        </div>
      </section>

      {/* ① 实时路由决策流（观测台主视图） */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <h3 className="mb-3 flex items-center gap-2 text-sm font-semibold">
          <Activity className="h-4 w-4 text-green-500" />路由决策流（实时）
        </h3>
        <div className="overflow-x-auto">
          <table className="w-full min-w-[620px] text-left text-sm">
            <thead>
              <tr className="border-b border-gray-200 dark:border-gray-700">
                <th className="pb-2 font-medium text-gray-500">时间</th>
                <th className="pb-2 font-medium text-gray-500">模型</th>
                <th className="pb-2 font-medium text-gray-500">命中通道</th>
                <th className="pb-2 font-medium text-gray-500">选择原因</th>
                <th className="pb-2 font-medium text-gray-500">首字</th>
                <th className="pb-2 font-medium text-gray-500">状态</th>
              </tr>
            </thead>
            <tbody>
              {decisions.length === 0 && (
                <tr><td colSpan={6} className="py-6 text-center text-xs text-gray-400">暂无决策记录（后端未提供观测端点）</td></tr>
              )}
              {decisions.map((d, i) => (
                <tr key={i} className="border-b border-gray-100 dark:border-gray-800">
                  <td className="py-2 font-mono text-xs text-gray-500">{d.time}</td>
                  <td className="py-2 font-mono text-xs">{d.model}</td>
                  <td className="py-2 font-mono text-xs">{d.channel}</td>
                  <td className="py-2 text-xs text-gray-600 dark:text-gray-300">{d.reason}</td>
                  <td className="py-2 font-mono text-xs">{d.ttft_ms == null ? '—' : `${d.ttft_ms}ms`}</td>
                  <td className="py-2">
                    <span className={`rounded px-1.5 py-0.5 text-[10px] ${d.status === 'ok' ? 'bg-green-100 text-green-700 dark:bg-green-900/30' : 'bg-red-100 text-red-700 dark:bg-red-900/30'}`}>
                      {d.status === 'ok' ? '成功' : '失败'}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="mt-2 text-[11px] text-gray-400">最多保留最近 100 条命名链选择/故障转移记录，每 10 秒刷新。</p>
      </div>

      {/* ② 通道熔断状态（实时） */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <h3 className="mb-3 flex items-center gap-2 text-sm font-semibold"><ListOrdered className="h-4 w-4" />通道熔断状态（实时）</h3>
        <div className="overflow-x-auto">
          <table className="w-full min-w-[560px] text-left text-sm">
            <thead>
              <tr className="border-b border-gray-200 dark:border-gray-700">
                <th className="pb-2 font-medium text-gray-500">通道</th>
                <th className="pb-2 font-medium text-gray-500">状态</th>
                <th className="pb-2 font-medium text-gray-500">连续失败</th>
                <th className="pb-2 font-medium text-gray-500">请求数</th>
                <th className="pb-2 font-medium text-gray-500">错误数</th>
              </tr>
            </thead>
            <tbody>
              {stats.length === 0 && (
                <tr><td colSpan={5} className="py-6 text-center text-xs text-gray-400">暂无熔断数据（后端未提供观测端点）</td></tr>
              )}
              {stats.map(s => (
                <tr key={s.channel} className="border-b border-gray-100 dark:border-gray-800">
                  <td className="py-2 font-mono text-xs">{s.channel}</td>
                  <td className="py-2">
                    <span className={`rounded px-1.5 py-0.5 text-[10px] ${STATE_STYLE[s.state].cls}`}>{STATE_STYLE[s.state].label}</span>
                  </td>
                  <td className="py-2 font-mono text-xs">{s.consecutiveFailures}</td>
                  <td className="py-2 font-mono text-xs">{s.totalRequests}</td>
                  <td className="py-2 font-mono text-xs">{s.failedRequests}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="mt-2 text-[11px] text-gray-400">closed 正常放行 · open 熔断跳过 · half_open 试探恢复（学 cc-switch 三态机）</p>
      </div>

      {/* ③ 高级设置（折叠，开箱即用默认收起） */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <button
          onClick={() => setShowAdvanced(!showAdvanced)}
          className="flex w-full items-center justify-between p-5 text-left"
        >
          <span className="flex items-center gap-2 text-sm font-semibold">
            <Settings2 className="h-4 w-4" />高级设置（默认已开箱即用，一般无需调整）
          </span>
          <ChevronDown className={`h-4 w-4 transition-transform ${showAdvanced ? 'rotate-180' : ''}`} />
        </button>
        {showAdvanced && (
          <div className="space-y-4 border-t border-gray-200 p-5 dark:border-gray-700">
            <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
              {/* 路由策略 */}
              <div>
                <h4 className="mb-2 flex items-center gap-1.5 text-sm font-medium"><Shuffle className="h-3.5 w-3.5" />路由策略</h4>
                <div className="space-y-2">
                  <select
                    value={config.strategy}
                    onChange={e => update('strategy', e.target.value as any)}
                    className="w-full rounded border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-700"
                  >
                    {ROUTING_STRATEGIES.map(s => <option key={s.id} value={s.id}>{s.label}</option>)}
                  </select>
                  <div>
                    <label className="mb-1 flex items-center gap-1 text-xs text-gray-500"><Clock className="h-3 w-3" />延迟窗口（秒）</label>
                    <input
                      type="number" value={config.latency_window_seconds}
                      onChange={e => update('latency_window_seconds', parseInt(e.target.value) || 60)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                </div>
              </div>

              {/* 黏性路由 */}
              <div>
                <h4 className="mb-2 flex items-center gap-1.5 text-sm font-medium"><Zap className="h-3.5 w-3.5 text-amber-500" />黏性路由（省 token）</h4>
                <div className="space-y-2">
                  <label className="flex items-center gap-2 text-sm">
                    <input
                      type="checkbox" checked={config.sticky.enabled}
                      onChange={e => updateNested('sticky', 'enabled', e.target.checked)}
                      className="h-4 w-4"
                    />
                    启用（同会话命中上游 prompt cache）
                  </label>
                  <select
                    value={config.sticky.granularity}
                    onChange={e => updateNested('sticky', 'granularity', e.target.value)}
                    disabled={!config.sticky.enabled}
                    className="w-full rounded border border-gray-300 px-2 py-1.5 text-sm disabled:opacity-50 dark:border-gray-600 dark:bg-gray-700"
                  >
                    {STICKY_GRANULARITIES.map(g => <option key={g.id} value={g.id}>{g.label}</option>)}
                  </select>
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">TTL（秒）</label>
                    <input
                      type="number" value={config.sticky.ttl_seconds}
                      onChange={e => updateNested('sticky', 'ttl_seconds', parseInt(e.target.value) || 300)}
                      disabled={!config.sticky.enabled}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm disabled:opacity-50 dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                </div>
              </div>

              {/* 熔断器 */}
              <div>
                <h4 className="mb-2 flex items-center gap-1.5 text-sm font-medium"><ShieldAlert className="h-3.5 w-3.5 text-red-500" />熔断器（三态）</h4>
                <div className="grid grid-cols-2 gap-2">
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">连续失败（次）</label>
                    <input
                      type="number" value={config.circuit_breaker.failure_threshold}
                      onChange={e => updateNested('circuit_breaker', 'failure_threshold', parseInt(e.target.value) || 5)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">错误率（%）</label>
                    <input
                      type="number" value={config.circuit_breaker.error_rate_threshold}
                      onChange={e => updateNested('circuit_breaker', 'error_rate_threshold', parseInt(e.target.value) || 50)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">最小请求数</label>
                    <input
                      type="number" value={config.circuit_breaker.min_requests}
                      onChange={e => updateNested('circuit_breaker', 'min_requests', parseInt(e.target.value) || 5)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">恢复等待（秒）</label>
                    <input
                      type="number" value={config.circuit_breaker.recovery_timeout_seconds}
                      onChange={e => updateNested('circuit_breaker', 'recovery_timeout_seconds', parseInt(e.target.value) || 30)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                  <div className="col-span-2">
                    <label className="mb-1 block text-xs text-gray-500">恢复成功阈值（次）</label>
                    <input
                      type="number" value={config.circuit_breaker.recovery_success_threshold}
                      onChange={e => updateNested('circuit_breaker', 'recovery_success_threshold', parseInt(e.target.value) || 3)}
                      className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-sm dark:border-gray-600 dark:bg-gray-700"
                    />
                  </div>
                </div>
              </div>

              {/* 超时 + 兜底 */}
              <div>
                <h4 className="mb-2 flex items-center gap-1.5 text-sm font-medium"><Timer className="h-3.5 w-3.5" />超时与兜底</h4>
                <div className="space-y-2">
                  <div className="grid grid-cols-3 gap-2">
                    <div>
                      <label className="mb-1 block text-xs text-gray-500">流式首字</label>
                      <input
                        type="number" value={config.timeout.streaming_first_byte}
                        onChange={e => updateNested('timeout', 'streaming_first_byte', parseInt(e.target.value) || 30)}
                        className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-xs text-gray-500">流式空闲</label>
                      <input
                        type="number" value={config.timeout.streaming_idle}
                        onChange={e => updateNested('timeout', 'streaming_idle', parseInt(e.target.value) || 60)}
                        className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700"
                      />
                    </div>
                    <div>
                      <label className="mb-1 block text-xs text-gray-500">非流式</label>
                      <input
                        type="number" value={config.timeout.non_streaming}
                        onChange={e => updateNested('timeout', 'non_streaming', parseInt(e.target.value) || 120)}
                        className="w-full rounded border border-gray-300 px-2 py-1 font-mono text-xs dark:border-gray-600 dark:bg-gray-700"
                      />
                    </div>
                  </div>
                  <div>
                    <label className="mb-1 block text-xs text-gray-500">全挂兜底</label>
                    <select
                      value={config.when_all_unhealthy}
                      onChange={e => update('when_all_unhealthy', e.target.value as any)}
                      className="w-full rounded border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-700"
                    >
                      {WHEN_ALL_UNHEALTHY_OPTIONS.map(o => <option key={o.id} value={o.id}>{o.label}</option>)}
                    </select>
                  </div>
                </div>
              </div>
            </div>

            {/* Auto capability 匹配 */}
            <div className="border-t border-gray-100 pt-3 dark:border-gray-800">
              <label className="flex items-center gap-2 text-sm">
                <input
                  type="checkbox" checked={config.auto_mode.capability_match}
                  onChange={e => updateNested('auto_mode', 'capability_match', e.target.checked)}
                  className="h-4 w-4"
                />
                Auto capability 匹配（vision/pdf 硬能力必须满足，搜索软能力可降级）
              </label>
            </div>
          </div>
        )}
      </div>

      <StatusBar busy={busy} onClear={() => {}} />
    </div>
  )
}
