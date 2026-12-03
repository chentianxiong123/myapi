import { useEffect, useState } from 'react'
import { api } from '@/lib/api'
import type { StatsSummary, ProviderStat, TrendPoint, DailyPoint } from '@/lib/types'
import StatsHero from '@/components/StatsHero'
import TrendChart from '@/components/TrendChart'
import ProviderStats from '@/components/ProviderStats'
import Heatmap from '@/components/Heatmap'
import DateRangePicker, { type RangeSelection } from '@/components/DateRangePicker'

type Tab = 'providers' | 'models'

export default function Dashboard() {
  const [stats, setStats] = useState<StatsSummary | null>(null)
  const [providers, setProviders] = useState<ProviderStat[]>([])
  const [trend, setTrend] = useState<TrendPoint[]>([])
  const [daily, setDaily] = useState<DailyPoint[]>([])
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [range, setRange] = useState<RangeSelection>({ preset: '7d' })
  const [tab, setTab] = useState<Tab>('providers')

  useEffect(() => { load() }, [range])

  async function load() {
    setLoading(true)
    setError(null)
    try {
      const [s, p, t, d] = await Promise.all([
        api.getStats(), api.getProviderStats(), api.getTrend(24), api.getDaily(371),
      ])
      setStats(s); setProviders(p); setTrend(t); setDaily(d)
    } catch (e) {
      // 不伪造数据：失败时清空 + 记错误，让用户看到真实状态
      setStats(null); setProviders([]); setTrend([]); setDaily([])
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setLoading(false)
    }
  }

  const tabs: Array<{ id: Tab; label: string }> = [
    { id: 'providers', label: 'Provider 统计' },
    { id: 'models', label: '模型统计' },
  ]

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">仪表盘</h2>
          <p className="text-sm text-gray-500">网关整体运行概览：请求量、成功率、token 与供应商分布</p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <DateRangePicker selection={range} onChange={setRange} />
        </div>
      </div>
      {error && (
        <div className="flex items-start gap-2 rounded-lg border border-red-300 bg-red-50 px-4 py-3 text-sm text-red-700 dark:border-red-700 dark:bg-red-900/30 dark:text-red-300">
          <div>
            <div className="font-medium">统计数据加载失败</div>
            <div className="text-xs opacity-80">{error}</div>
            <div className="mt-1 text-xs opacity-60">请确认 myapi 网关在运行，且已产生请求日志。</div>
          </div>
        </div>
      )}
      <StatsHero stats={stats} loading={loading} />
      {range.preset === 'all' ? (
        <Heatmap data={daily.map(d => ({ date: d.date, requests: d.requests, tokens: d.total_tokens }))} loading={loading} />
      ) : (
        <TrendChart data={trend} loading={loading} />
      )}
      <div className="flex gap-1 rounded-lg bg-gray-100 p-1 dark:bg-gray-700">
        {tabs.map(t => (
          <button key={t.id} onClick={() => setTab(t.id)}
            className={`rounded-md px-4 py-1.5 text-sm ${tab === t.id ? 'bg-white font-semibold text-gray-900 dark:text-white shadow dark:bg-gray-800' : 'text-gray-500 hover:text-gray-900 dark:hover:text-gray-100'}`}>
            {t.label}
          </button>
        ))}
      </div>
      {tab === 'providers' && <ProviderStats providers={providers} loading={loading} />}
      {tab === 'models' && (
        <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
          <h3 className="mb-4 text-sm font-semibold">模型统计</h3>
          <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead><tr className="border-b border-gray-200 dark:border-gray-700">
              <th className="pb-2 font-medium text-gray-500">模型</th>
              <th className="pb-2 font-medium text-gray-500">请求数</th>
              <th className="pb-2 font-medium text-gray-500">输入</th>
              <th className="pb-2 font-medium text-gray-500">输出</th>
              <th className="pb-2 font-medium text-gray-500">缓存命中率</th>
            </tr></thead>
            <tbody>
              {providers.flatMap(p => p.name ? [{
                model: p.name, count: p.total_requests, input: p.total_input_tokens,
                output: p.total_output_tokens, cache_hit: p.cache_hit_rate,
              }] : []).map((m, i) => (
                <tr key={i} className="border-b border-gray-100 dark:border-gray-800">
                  <td className="py-2 font-mono text-xs">{m.model}</td>
                  <td className="py-2">{m.count}</td>
                  <td className="py-2 font-mono text-xs">{m.input.toLocaleString()}</td>
                  <td className="py-2 font-mono text-xs">{m.output.toLocaleString()}</td>
                  <td className="py-2 font-mono text-xs">{m.cache_hit.toFixed(1)}%</td>
                </tr>
              ))}
            </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  )
}
