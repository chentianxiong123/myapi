import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Status from '@/pages/Status'
import Toast from '@/components/Toast'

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
    expect(screen.getAllByText('30天').length).toBeGreaterThan(0)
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

  /** 可注入失败响应/抛错的 fetch mock，用于覆盖各按钮的错误分支 */
  const defaultRoutes: Record<string, unknown> = {
    '/api/system/status': sys, '/api/storage/status': storage,
    '/stats/errors': errors, '/stats/latency': latency,
  }
  function stubFetchWith(routes: Record<string, unknown> = {}, failures: Record<string, unknown> = {}) {
    const fetchMock = vi.fn(async (input: string) => {
      const url = String(input)
      const badKey = Object.keys(failures).find(k => url.startsWith(k))
      if (badKey) {
        const bad = failures[badKey]
        if (bad instanceof Error || typeof bad === 'string') throw bad
        return bad as any
      }
      const key = Object.keys({ ...defaultRoutes, ...routes }).find(k => url.startsWith(k))
      const all = { ...defaultRoutes, ...routes }
      return key ? { ok: true, json: async () => all[key] } : { ok: false, status: 404, statusText: 'NF', json: async () => ({}) }
    })
    vi.stubGlobal('fetch', fetchMock)
    return fetchMock
  }

  it('手动探测抛 Error：提示真实错误并显示无通道空态', async () => {
    stubFetchWith({}, { '/v1/health/upstream': new Error('upstream timeout') })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /手动探测/ }))
    expect(await screen.findByText('探测失败：upstream timeout')).toBeInTheDocument()
    expect(screen.getByText('无启用的上游通道')).toBeInTheDocument()
  })

  it('手动探测抛非 Error 值：展示字符串形式错误', async () => {
    stubFetchWith({}, { '/v1/health/upstream': 'plain failure' })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /手动探测/ }))
    expect(await screen.findByText('探测失败：plain failure')).toBeInTheDocument()
  })

  it('探测响应缺 data：按空通道处理并提示完成', async () => {
    stubFetchWith({ '/v1/health/upstream': { object: 'list' } })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /手动探测/ }))
    expect(await screen.findByText('上游探测完成（手动触发）')).toBeInTheDocument()
    expect(screen.getByText('无启用的上游通道')).toBeInTheDocument()
  })

  it('探测到离线通道：显示离线图标与占位状态码', async () => {
    stubFetchWith({ '/v1/health/upstream': { object: 'list', data: [
      { provider: 'p2', channel: 'c2', live: false, status: 'unhealthy', status_code: 0, latency_ms: 0 },
    ] } })
    render(<Status />)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /手动探测/ }))
    expect(await screen.findByText('p2 / c2')).toBeInTheDocument()
    expect(screen.getByText('HTTP - · 0ms · unhealthy')).toBeInTheDocument()
  })

  it('重载返回 ok:false：提示 msg 中的真实原因', async () => {
    stubFetchWith({}, { '/api/reload': { ok: true, json: async () => ({ ok: false, msg: 'bad config' }) } })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /重载配置/ }))
    expect(await screen.findByText('重载失败：bad config')).toBeInTheDocument()
  })

  it('重载抛非 Error 值：展示字符串形式错误', async () => {
    stubFetchWith({}, { '/api/reload': 'reload broke' })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /重载配置/ }))
    expect(await screen.findByText('重载失败：reload broke')).toBeInTheDocument()
  })

  it('导出配置：生成 JSON blob 下载并提示成功', async () => {
    stubFetchWith({ '/api/config/export': { yaml: 'a: 1' } })
    const create = vi.fn(() => 'blob:config-mock')
    const revoke = vi.fn()
    Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: create })
    Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: revoke })
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')

    fireEvent.click(screen.getByRole('button', { name: /导出配置/ }))
    expect(await screen.findByText('已导出 YAML + 运行时配置')).toBeInTheDocument()
    expect(create).toHaveBeenCalledTimes(1)
    expect((create.mock.calls[0] as any[])[0]).toBeInstanceOf(Blob)
    expect(revoke).toHaveBeenCalledWith('blob:config-mock')
    expect(click).toHaveBeenCalledTimes(1)
  })

  it('导出配置抛 Error：提示失败原因', async () => {
    stubFetchWith({}, { '/api/config/export': new Error('export down') })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /导出配置/ }))
    expect(await screen.findByText('导出失败：export down')).toBeInTheDocument()
  })

  it('导出配置抛非 Error 值：展示字符串形式错误', async () => {
    stubFetchWith({}, { '/api/config/export': 'export broke' })
    render(<><Status /><Toast /></>)
    await screen.findByText('healthy')
    fireEvent.click(screen.getByRole('button', { name: /导出配置/ }))
    expect(await screen.findByText('导出失败：export broke')).toBeInTheDocument()
  })

  it('时间范围下拉切到近 1 小时：按 hours=1 重新拉取', async () => {
    const fetchMock = stubFetchWith()
    render(<Status />)
    await screen.findByText('healthy')
    fireEvent.change(screen.getAllByRole('combobox')[0], { target: { value: '1' } })
    expect(await screen.findByText('错误分布（近 1h）')).toBeInTheDocument()
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) => String(c[0]).includes('hours=1'))).toBe(true)
    })
  })

  it('运行时间不足 1 分钟、库大小达 MB 级时按真实量级展示', async () => {
    stubFetch({
      '/api/system/status': { ...sys, uptime_secs: 45 },
      '/api/storage/status': { ...storage, data: {
        ...storage.data,
        log_db: { ...storage.data.log_db, bytes: 2 * 1024 * 1024 },
      } },
    })
    render(<Status />)
    expect(await screen.findByText('45s')).toBeInTheDocument()
    expect(screen.getByText('2.0 MB')).toBeInTheDocument()
  })

  it('运行时间 1 小时以内按分秒展示', async () => {
    stubFetch({ '/api/system/status': { ...sys, uptime_secs: 125 } })
    render(<Status />)
    expect(await screen.findByText('2m 5s')).toBeInTheDocument()
  })
})
