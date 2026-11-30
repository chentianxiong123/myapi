import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Routing from '@/pages/Routing'

/** 一个完整的路由配置（字段与 RoutingConfig 一致，避免 undefined 崩溃） */
const routingConfig = {
  strategy: 'weight',
  latency_window_seconds: 99,
  sticky: { enabled: false, granularity: 'api-key', ttl_seconds: 600 },
  circuit_breaker: {
    failure_threshold: 7, error_rate_threshold: 60, min_requests: 9,
    recovery_timeout_seconds: 45, recovery_success_threshold: 4,
  },
  timeout: { streaming_first_byte: 11, streaming_idle: 22, non_streaming: 33 },
  when_all_unhealthy: 'fail',
  auto_mode: { enabled: false, capability_match: true },
}

/** 按 URL 分发 mock fetch：只有 /api/routing 一个读接口 + 同名 POST 保存接口 */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/routing': { routing: routingConfig },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('Routing（路由策略页）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('正常 mock API 返回真配置时渲染标题、决策流与熔断状态', async () => {
    stubFetch()
    render(<Routing />)

    expect(await screen.findByRole('heading', { name: '路由策略' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: /路由决策流（实时）/ })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: /通道熔断状态（实时）/ })).toBeInTheDocument()
    // 页面内建的观测数据（真渲染，不是空壳）
    expect(screen.getByText('web-search')).toBeInTheDocument()
    expect(screen.getAllByText('SenseNova · 带key-ipv4').length).toBeGreaterThan(0)
    expect(screen.getAllByText('成功').length).toBeGreaterThan(0)
    expect(screen.getAllByText('失败').length).toBeGreaterThan(0)
    expect(screen.getByText('熔断中')).toBeInTheDocument()
    // mock 配置确实生效：auto_mode.enabled = false → 复选框未勾选
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).not.toBeChecked()
  })

  it('API 失败时回退默认配置，不崩溃、不显示假配置值', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Routing />)

    expect(await screen.findByRole('heading', { name: '路由策略' })).toBeInTheDocument()
    // catch 分支回落 DEFAULT_ROUTING_CONFIG：auto_mode.enabled = true
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).toBeChecked()
    // 高级设置展开后应是默认的 60 秒，不是 mock 的 99 秒
    fireEvent.click(screen.getByRole('button', { name: /高级设置/ }))
    expect(screen.getAllByRole('spinbutton')[0]).toHaveValue(60)
    expect(screen.queryByDisplayValue('99')).not.toBeInTheDocument()
  })

  it('保存按钮向 /api/routing 发 POST 请求', async () => {
    stubFetch()
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    fireEvent.click(screen.getByRole('button', { name: /^保存$/ }))
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/routing') && c[1]?.method === 'POST')).toBe(true)
    })
  })

  it('恢复默认（confirm 同意）与高级设置折叠可用', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).not.toBeChecked()

    // 折叠区默认收起
    expect(screen.queryByText(/黏性路由（省 token）/)).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /高级设置/ }))
    expect(screen.getByText(/黏性路由（省 token）/)).toBeInTheDocument()
    expect(screen.getAllByRole('spinbutton')[0]).toHaveValue(99)

    fireEvent.click(screen.getByRole('button', { name: /恢复默认/ }))
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).toBeChecked()
    expect(screen.getAllByRole('spinbutton')[0]).toHaveValue(60)
    expect(globalThis.confirm).toHaveBeenCalled()
  })
})
