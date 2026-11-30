import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Status from '@/pages/Status'

const sys = {
  ok: true, status: 'healthy', version: { myapi: '1.4.0' },
  uptime_secs: 3725, started_at: '2026-11-29T16:00:00Z', log_storage: 'File',
  rollup: { retain_days: 30, interval_secs: 3600, max_rows: 50000 },
}
const storage = {
  ok: true, data: {
    log_db: { path: '/data/gateway-logs.db', bytes: 2048, rows: 12, rollup_rows: 3 },
    runtime_db: { path: '/data/runtime.db', bytes: 512, settings_count: 2 },
    retain_days: 30,
  },
}
const errors = { hours: 24, buckets: [{ bucket: '2xx', count: 10 }, { bucket: '5xx', count: 2 }], top_errors: [{ error: 'mock err', count: 2 }] }
const latency = { hours: 24, buckets: [
  { label: '<100ms', count: 3 }, { label: '100-500ms', count: 7 }, { label: '500ms-1s', count: 0 },
  { label: '1-3s', count: 2 }, { label: '3-10s', count: 0 }, { label: '>=10s', count: 0 },
], total: 12, avg_ms: 250, max_ms: 1200 }

/** 按 URL 分发 mock fetch */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/system/status': sys,
    '/api/storage/status': storage,
    '/stats/errors': errors,
    '/stats/latency': latency,
    '/v1/health/upstream': { object: 'list', data: [] },
    '/api/reload': { ok: true, yaml: true, settings: true, logs: true, msg: '配置已重新读取' },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('Status 页（系统监测，全部真数据）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('渲染标题 + 进程状态真数据', async () => {
    stubFetch()
    render(<Status />)
    expect(await screen.findByText('系统监测')).toBeInTheDocument()
    expect(await screen.findByText('healthy')).toBeInTheDocument()
    expect(screen.getByText(/1\.4\.0/)).toBeInTheDocument()
    expect(screen.getAllByText('File').length).toBeGreaterThan(0)
  })

  it('展示库状态（行数/大小/保留天数）', async () => {
    stubFetch()
    render(<Status />)
    await screen.findByText('healthy')
    expect(screen.getAllByText('12').length).toBeGreaterThan(0)
    expect(screen.getByText('2.0 KB')).toBeInTheDocument()
    expect(screen.getAllByText('30').length).toBeGreaterThan(0)
  })

  it('展示错误分布 + 延迟直方图', async () => {
    stubFetch()
    render(<Status />)
    await screen.findByText('healthy')
    expect(screen.getAllByText('2xx').length).toBeGreaterThan(0)
    expect(screen.getAllByText('5xx').length).toBeGreaterThan(0)
    expect(screen.getByText(/共 12 次/)).toBeInTheDocument()
    expect(screen.getByText(/均值 250ms/)).toBeInTheDocument()
  })

  it('API 失败时显示空态与错误条，不造假数据', async () => {
    stubFetch({
      '/api/system/status': { ok: false },
      '/api/storage/status': { ok: false, error: 'db down' },
      '/stats/errors': { error: { message: 'no data', type: 'api_error' } },
      '/stats/latency': { error: { message: 'no data', type: 'api_error' } },
    })
    render(<Status />)
    // 有错误提示条（Promise.allSettled 中 fulfilled 但 ok:false 不计 failed；空态由空数据触发）
    expect(await screen.findByText('系统监测')).toBeInTheDocument()
    expect(screen.getAllByText(/未加载到数据|无数据/).length).toBeGreaterThan(0)
    // 不应出现假的状态值
    expect(screen.queryByText('healthy')).not.toBeInTheDocument()
  })

  it('fetch 全部 reject 时显示失败条', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Status />)
    expect(await screen.findByText(/4 项数据加载失败/)).toBeInTheDocument()
    expect(screen.queryByText('healthy')).not.toBeInTheDocument()
  })

  it('手动探测按钮才发起上游请求，显示通道结果', async () => {
    const fetchMock = vi.fn(async (input: string) => {
      const url = String(input)
      if (url.startsWith('/v1/health/upstream')) return { ok: true, json: async () => ({
        object: 'list', data: [{ provider: 'p', channel: 'c', live: true, status: 'healthy', status_code: 200, latency_ms: 30, error: '' }],
      }) }
      const routes: Record<string, unknown> = {
        '/api/system/status': sys, '/api/storage/status': storage,
        '/stats/errors': errors, '/stats/latency': latency,
      }
      const key = Object.keys(routes).find(k => url.startsWith(k))
      return key ? { ok: true, json: async () => routes[key] } : { ok: false, status: 404, statusText: 'NF', json: async () => ({}) }
    })
    vi.stubGlobal('fetch', fetchMock)
    render(<Status />)
    await screen.findByText('healthy')
    // 初始不显示通道
    expect(screen.queryByText('p / c')).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /手动探测/ }))
    expect(await screen.findByText('p / c')).toBeInTheDocument()
    expect(fetchMock.mock.calls.some((c: any[]) => String(c[0]).startsWith('/v1/health/upstream'))).toBe(true)
  })

  it('重载按钮调用 /api/reload', async () => {
    stubFetch()
    render(<Status />)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /重载配置/ }))
    await waitFor(() => {
      expect(screen.getByText(/重载配置/)).toBeInTheDocument()
    })
    // reload 是 POST，api.postJSON 发请求
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/reload'))).toBe(true)
  })
})
