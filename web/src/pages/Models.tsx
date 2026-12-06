import { Fragment, useEffect, useState } from 'react'
import { Activity, AlertTriangle, ChevronDown, Gauge, Layers, PauseCircle, ShieldCheck } from 'lucide-react'
import type { ExposedModel, ModelRoute, ModelKind } from '@/lib/types'

// 模型健康度台（只读，被动统计真实请求，学 LiteLLM cooldown：非主动探测）
// 一个模型（alias）由多条通道供（跨供应商），按权重路由
// 健康度/熔断/路由分流/通道来源 全部来自真实请求的被动统计

// 被动统计的通道健康（接口暂未提供该字段；无数据时一律显示"无数据"，绝不 mock；字段学 LiteLLM cooldown_handlers）
interface ChannelHealth {
  requests: number        // 窗口内请求数
  success_rate: number    // 成功率 %
  avg_ttft_ms: number     // 平均首字
  error_count: number     // 错误数
  cooldown_until?: number // 熔断截止时间戳（有=熔断中）
  cooldown_reason?: string
}

// 一个模型下某条路由的运行态（= 通道引用 + 被动健康）
interface ModelRouteHealth extends ModelRoute {
  health: ChannelHealth
}

// 带健康度的模型（= ExposedModel，但 routes 带 health）
interface ModelWithHealth extends Omit<ExposedModel, 'routes'> {
  routes: ModelRouteHealth[]
}

// 模型整体健康：由各通道加权聚合；没有任何请求时是「无数据」，不是健康/100%
type ModelHealthStatus = 'healthy' | 'degraded' | 'error' | 'no-data'

interface ModelHealthAgg {
  status: ModelHealthStatus
  successRate: number
  avgTtft: number
  requests: number
}

function modelHealth(m: ModelWithHealth): ModelHealthAgg {
  const routes = m.routes as ModelRouteHealth[]
  const totalReq = routes.reduce((s, r) => s + r.health.requests, 0)
  if (totalReq === 0) return { status: 'no-data', successRate: 0, avgTtft: 0, requests: 0 }
  const weighted = routes.reduce((s, r) => s + r.health.success_rate * r.health.requests, 0) / totalReq
  const ttft = routes.reduce((s, r) => s + r.health.avg_ttft_ms * r.health.requests, 0) / totalReq
  const status = weighted >= 99 ? 'healthy' : weighted >= 90 ? 'degraded' : 'error'
  return { status, successRate: weighted, avgTtft: ttft, requests: totalReq }
}

// 路由实际命中比（按权重归一化）
function hitRatio(m: ModelWithHealth): Array<{ route: ModelRouteHealth; pct: number }> {
  const routes = m.routes as ModelRouteHealth[]
  const totalW = routes.reduce((s, r) => s + r.weight, 0)
  return routes.map(r => ({ route: r, pct: totalW > 0 ? Math.round((r.weight / totalW) * 100) : 0 }))
}

const KIND_LABEL: Record<ModelKind, string> = {
  chat: '对话', webSearch: '搜索', webFetch: '抓取', embedding: '嵌入', vision: '识图',
}

export default function Models() {
  const [models, setModels] = useState<ModelWithHealth[]>([])
  const [loading, setLoading] = useState(true)
  const [expanded, setExpanded] = useState<string | null>(null)

  useEffect(() => { loadModels() }, [])

  async function loadModels() {
    try {
      const res = await fetch('/v1/models')
      const data = await res.json()
      const list = Array.isArray(data?.data) ? data.data : []
      // 真实模型只有 id/owned_by，没有被动健康数据 → 映射成空健康结构（0 请求 / 无熔断），不编造统计
      setModels(list.map((m: any) => ({
        id: m.id || '',
        alias: m.id || '',
        kind: 'chat' as ModelKind,
        routes: [],
      })))
    } catch {
      setModels([])
    } finally { setLoading(false) }
  }

  if (loading) return <div className="animate-pulse text-gray-500">加载中…</div>

  const summary = {
    total: models.length,
    healthy: models.filter(m => modelHealth(m).status === 'healthy').length,
    degraded: models.filter(m => modelHealth(m).status === 'degraded').length,
    error: models.filter(m => modelHealth(m).status === 'error').length,
    noData: models.filter(m => modelHealth(m).status === 'no-data').length,
  }

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      {/* 头部（只读，无编辑按钮） */}
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">模型健康度（{models.length}）</h2>
          <p className="text-sm text-gray-500">
            被动统计真实请求 · 健康度 / 熔断 / 路由分流 / 通道来源（配置在供应商页）
          </p>
        </div>
      </div>

      {/* 总览卡（学 StatsHero） */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
        {[
          { label: '模型总数', value: summary.total, sub: '对外暴露', icon: Layers, color: 'text-gray-900 dark:text-white' },
          { label: '未采集', value: summary.noData, sub: '无请求数据', icon: Activity, color: 'text-gray-500' },
          { label: '健康', value: summary.healthy, sub: '≥99% 成功率', icon: ShieldCheck, color: 'text-green-600' },
          { label: '降级', value: summary.degraded, sub: '90~99%', icon: AlertTriangle, color: 'text-amber-600' },
          { label: '异常', value: summary.error, sub: '<90% / 熔断', icon: PauseCircle, color: 'text-red-600' },
        ].map(c => (
          <div key={c.label} className="rounded-xl border border-gray-200 bg-white p-4 dark:border-gray-700 dark:bg-gray-800">
            <div className="flex items-center gap-2 text-xs text-gray-400"><c.icon className={`h-4 w-4 ${c.color}`} />{c.label}</div>
            <div className="mt-1 text-2xl font-semibold tabular-nums">{c.value}</div>
            <div className="text-xs text-gray-400">{c.sub}</div>
          </div>
        ))}
      </div>

      {/* 模型聚合表（只读，点开展开通道详情） */}
      <div className="overflow-x-auto rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <table className="w-full text-left text-sm">
          <thead><tr className="border-b border-gray-200 dark:border-gray-700">
            <th className="px-4 py-3 font-medium text-gray-500">模型</th>
            <th className="px-3 py-3 font-medium text-gray-500">类型</th>
            <th className="px-3 py-3 font-medium text-gray-500">状态</th>
            <th className="px-3 py-3 font-medium text-gray-500">成功率</th>
            <th className="px-3 py-3 font-medium text-gray-500">首字</th>
            <th className="px-3 py-3 font-medium text-gray-500">请求数</th>
            <th className="px-3 py-3 font-medium text-gray-500">通道</th>
            <th className="w-10 px-3 py-3"></th>
          </tr></thead>
          <tbody>
            {models.map((m) => {
              const agg = modelHealth(m)
              const noData = agg.status === 'no-data'
              const statusColor = noData ? 'bg-gray-400' : agg.status === 'healthy' ? 'bg-green-500' : agg.status === 'degraded' ? 'bg-amber-500' : 'bg-red-500'
              const statusText = noData ? '无数据' : agg.status === 'healthy' ? '健康' : agg.status === 'degraded' ? '降级' : '异常'
              const open = expanded === m.id
              return (
                <Fragment key={m.id}>
                  <tr
                    className={`cursor-pointer border-b border-gray-100 hover:bg-gray-50 dark:border-gray-800 dark:hover:bg-gray-700/50 ${open ? 'bg-gray-50 dark:bg-gray-700/30' : ''}`}
                    onClick={() => setExpanded(open ? null : (m.id ?? null))}
                  >
                    <td className="px-4 py-3 font-mono text-xs font-semibold">{m.alias}</td>
                    <td className="px-3 py-3"><span className="rounded bg-gray-100 px-1.5 py-0.5 text-[10px] text-gray-500 dark:bg-gray-700">{KIND_LABEL[m.kind || 'chat']}</span></td>
                    <td className="px-3 py-3">
                      <span className="flex items-center gap-1.5 text-xs">
                        <span className={`h-2 w-2 rounded-full ${statusColor}`} />
                        <span className="text-gray-500">{statusText}</span>
                      </span>
                    </td>
                    <td className="px-3 py-3 font-mono text-xs">{noData ? '—' : `${agg.successRate.toFixed(1)}%`}</td>
                    <td className="px-3 py-3 font-mono text-xs">{noData ? '—' : `${Math.round(agg.avgTtft)}ms`}</td>
                    <td className="px-3 py-3 font-mono text-xs">{agg.requests.toLocaleString()}</td>
                    <td className="px-3 py-3 text-xs text-gray-500">{m.routes.length} 条</td>
                    <td className="px-3 py-3 text-right">
                      <div className="flex items-center justify-end gap-1">
                        <button
                          onClick={e => { e.stopPropagation(); window.location.hash = `#/chat?model=${encodeURIComponent(m.alias)}` }}
                          className="rounded border border-gray-300 px-1.5 py-0.5 text-[10px] text-gray-500 hover:bg-gray-100 dark:border-gray-600 dark:hover:bg-gray-700"
                        >测试</button>
                        <ChevronDown className={`h-4 w-4 text-gray-400 transition-transform ${open ? 'rotate-180' : ''}`} />
                      </div>
                    </td>
                  </tr>
                  {open && (
                    <tr className="border-b border-gray-100 dark:border-gray-800">
                      <td colSpan={8} className="bg-gray-50/60 px-4 py-3 dark:bg-gray-900/40">
                        {m.routes.length === 0 ? (
                          <div className="py-2 text-center text-xs text-gray-400">无通道来源（配置在 Providers 页）</div>
                        ) : (
                          <div className="space-y-2">
                            {hitRatio(m).map(({ route, pct }) => {
                              const h = route.health
                              const cooling = !!h.cooldown_until && h.cooldown_until > Date.now()
                              return (
                                <div key={route.id} className={`rounded-lg border p-2 ${cooling ? 'border-red-200 bg-red-50/50 dark:border-red-900/40 dark:bg-red-900/10' : 'border-gray-200 dark:border-gray-700'}`}>
                                  <div className="flex flex-wrap items-center gap-2 text-xs">
                                    <span className="font-medium text-gray-700 dark:text-gray-300">{route.provider_name}</span>
                                    <span className="text-gray-400">·</span>
                                    <span className="font-mono text-gray-500">{route.channel_name}</span>
                                    <span className="ml-auto flex items-center gap-1">
                                      {cooling && <PauseCircle className="h-3.5 w-3.5 text-red-500" />}
                                      <Gauge className="h-3 w-3 text-gray-400" />
                                      <span className="font-mono text-gray-500">{pct}%</span>
                                    </span>
                                  </div>
                                  <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11px] text-gray-400">
                                    <span className="font-mono">{route.real_name}</span>
                                    <span>·</span>
                                    <span>成功率 {h.success_rate.toFixed(1)}%</span>
                                    <span>·</span>
                                    <span>首字 {h.avg_ttft_ms}ms</span>
                                    <span>·</span>
                                    <span>{h.requests} 次 · {h.error_count} 错</span>
                                  </div>
                                  <div className="mt-1 h-1 overflow-hidden rounded-full bg-gray-100 dark:bg-gray-700">
                                    <div className={`h-full ${cooling ? 'bg-red-400' : 'bg-gray-800'}`} style={{ width: `${pct}%` }} />
                                  </div>
                                  {cooling && h.cooldown_reason && (
                                    <div className="mt-1 text-[11px] text-red-600 dark:text-red-400">
                                      熔断中 · 剩 {Math.ceil((h.cooldown_until! - Date.now()) / 1000)}s · {h.cooldown_reason}
                                    </div>
                                  )}
                                </div>
                              )
                            })}
                          </div>
                        )}
                      </td>
                    </tr>
                  )}
                </Fragment>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}
