import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import Dashboard from '@/pages/Dashboard'

/** /stats/summary → StatsSummary（字段按 src/lib/types.ts + StatsHero 实际读取） */
const summary = {
  total_requests: 1234,
  success_count: 1172,
  success_rate: 95.0,   // 后端返回百分点（95.0 = 95%），不是小数比例
  error_count: 62,
  error_rate: 5.0,     // 百分点：5.0 = 5%
  total_input_tokens: 355000,
  total_output_tokens: 101000,
  total_cache_creation_tokens: 12300,
  total_cache_read_tokens: 89000,
  real_total_tokens: 558300,
  cache_hit_rate: 39.4,   // 百分点：39.4 = 39.4%
  avg_ttft_ms: 245,
  avg_latency_ms: 1800,
  avg_speed_tps: 45,
  active_providers: 2,
  total_providers: 2,
}

/** /stats/providers → ProviderStat[]（ProviderStats / 模型统计表读取的字段） */
const providers = [
  {
    name: 'deepseek',
    base_url: 'https://api.deepseek.com',
    status: 'healthy',
    total_requests: 900,
    avg_ttft_ms: 180,
    error_rate: 2.0,
    weight: 1,
    total_input_tokens: 10000,
    total_output_tokens: 5000,
    total_cache_read_tokens: 2000,
    total_cache_creation_tokens: 500,
    cache_hit_rate: 30.0,
  },
]

/** /stats/trend?hours=24 → TrendPoint[]（TrendChart 读取 time/requests/input_tokens） */
const trend = [
  { time: '10:00', requests: 12, avg_ttft_ms: 200, errors: 1, input_tokens: 100, output_tokens: 50, cache_read_tokens: 20 },
  { time: '11:00', requests: 18, avg_ttft_ms: 220, errors: 0, input_tokens: 150, output_tokens: 70, cache_read_tokens: 30 },
]

/** /stats/daily?days=371 → DailyPoint[]（Heatmap 读取 date/requests/total_tokens） */
const daily = [
  { date: '2026-11-29', requests: 30, input_tokens: 100, output_tokens: 50, cache_read_tokens: 20, cache_creation_tokens: 5, total_tokens: 175 },
]

/** 按 URL 分发 mock fetch：Dashboard 并发打 4 个 API */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/stats/summary': summary,
    '/stats/providers': providers,
    '/stats/trend': trend,
    '/stats/daily': daily,
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('Dashboard 页（仪表盘）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
  })

  it('按 URL 分发真数据：统计卡 + Provider 表 + 趋势区全部渲染', async () => {
    stubFetch()
    render(<Dashboard />)

    // StatsHero：请求数 / 成功率 / 错误率 / 平均首字
    expect(await screen.findByText('1,234')).toBeInTheDocument()
    expect(screen.getByText('成功 95.0%')).toBeInTheDocument()
    expect(screen.getByText('5.0%')).toBeInTheDocument()
    expect(screen.getByText('245ms')).toBeInTheDocument()
    // ProviderStats：供应商名 / 请求数 / 平均 TTFT
    expect(screen.getByText('Provider 状态')).toBeInTheDocument()
    expect(screen.getByText('deepseek')).toBeInTheDocument()
    expect(screen.getByText('900')).toBeInTheDocument()
    expect(screen.getByText('180ms')).toBeInTheDocument()
    // TrendChart
    expect(screen.getByText('趋势')).toBeInTheDocument()

    // 四个 API 都按各自 URL 命中
    const urls = (globalThis.fetch as any).mock.calls.map((c: any[]) => String(c[0]))
    expect(urls.some((u: string) => u.startsWith('/stats/summary'))).toBe(true)
    expect(urls.some((u: string) => u.startsWith('/stats/providers'))).toBe(true)
    expect(urls.some((u: string) => u.startsWith('/stats/trend'))).toBe(true)
    expect(urls.some((u: string) => u.startsWith('/stats/daily'))).toBe(true)
  })

  it('fetch 全部 reject：显示“统计数据加载失败”且不伪造数据', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Dashboard />)

    expect(await screen.findByText('统计数据加载失败')).toBeInTheDocument()
    expect(screen.getByText('backend down')).toBeInTheDocument()
    expect(screen.queryByText('1,234')).not.toBeInTheDocument()
    expect(screen.queryByText('deepseek')).not.toBeInTheDocument()
  })

  it('API 返回非 ok：同样失败并清空真数据', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({
      ok: false, status: 500, statusText: 'Internal Server Error', json: async () => ({}),
    })))
    render(<Dashboard />)

    expect(await screen.findByText('统计数据加载失败')).toBeInTheDocument()
    expect(screen.getByText('500 Internal Server Error')).toBeInTheDocument()
    expect(screen.queryByText('900')).not.toBeInTheDocument()
  })

  it('切到“模型统计”标签：渲染模型表（请求数/输入/缓存命中率）并可切回', async () => {
    stubFetch()
    render(<Dashboard />)
    await screen.findByText('1,234')

    fireEvent.click(screen.getByRole('button', { name: '模型统计' }))
    expect(await screen.findByText('输入')).toBeInTheDocument()
    expect(screen.getAllByText('deepseek').length).toBeGreaterThan(0)
    expect(screen.getByText('10,000')).toBeInTheDocument()
    expect(screen.getByText('30.0%')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: 'Provider 统计' }))
    expect(screen.getByText('Provider 状态')).toBeInTheDocument()
  })

  it('日期范围切“全部”：重新按 URL 拉数据并改为热力图', async () => {
    stubFetch()
    render(<Dashboard />)
    await screen.findByText('1,234')
    expect(screen.getByText('趋势')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /7 天/ }))
    fireEvent.click(screen.getByRole('button', { name: '全部' }))

    expect(await screen.findByText('使用热力图')).toBeInTheDocument()
    expect(screen.queryByText('趋势')).not.toBeInTheDocument()
    const trendCalls = (globalThis.fetch as any).mock.calls
      .filter((c: any[]) => String(c[0]).startsWith('/stats/trend'))
    expect(trendCalls.length).toBeGreaterThanOrEqual(2)
  })
})
