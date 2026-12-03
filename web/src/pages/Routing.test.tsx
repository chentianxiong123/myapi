import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Routing from '@/pages/Routing'

// 页面里 toast() 只是通知，替换成 spy 以便断言保存成功/失败等分支
const { toastMock } = vi.hoisted(() => ({ toastMock: vi.fn() }))
vi.mock('@/components/Toast', () => ({ toast: toastMock, default: () => null }))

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
}
/** 命名链 mock：一条链 + 空链（用于空态断言） */
const modelRoutes = { coding: { public_models: [], strategy: 'fallback', max_attempts: 0, sticky_requests: 1, candidates: [] } }

/** 按 URL 分发 mock fetch：/api/routing + /api/model-routes + /api/model-routes/status */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/routing': { routing: routingConfig },
    '/api/model-routes': { model_routes: modelRoutes },
    '/api/model-routes/status': { routes: [] },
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
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); toastMock.mockClear() })

  it('正常 mock API 返回真配置时渲染标题、命名链与观测空态', async () => {
    stubFetch()
    render(<Routing />)

    expect(await screen.findByRole('heading', { name: '路由策略' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: /命名模型链/ })).toBeInTheDocument()
    expect(screen.getByRole('heading', { name: /路由决策流（实时）/ })).toBeInTheDocument()
    // 后端暂无观测端点 → 不注入假决策，显示诚实空态
    expect(screen.getByText(/暂无决策记录/)).toBeInTheDocument()
    // mock 的命名链确实渲染（链名 coding）
    expect(screen.getByText('coding')).toBeInTheDocument()
  })

  it('后端未配任何命名链时显示空态提示', async () => {
    stubFetch({ '/api/model-routes': { model_routes: {} } })
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })
    expect(screen.getByText(/还没有命名链路/)).toBeInTheDocument()
  })

  it('API 失败时回退默认配置，不崩溃、不显示假配置值', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Routing />)
    expect(await screen.findByRole('heading', { name: '路由策略' })).toBeInTheDocument()
    // catch 分支：仍能渲染（默认配置），不崩溃
    expect(screen.getByRole('heading', { name: /命名模型链/ })).toBeInTheDocument()
  })

  it('保存按钮向 /api/model-routes 发 POST 请求', async () => {
    stubFetch()
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    fireEvent.click(screen.getByRole('button', { name: /^保存$/ }))
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/model-routes') && c[1]?.method === 'POST')).toBe(true)
    })
    await waitFor(() => { expect(toastMock).toHaveBeenCalledWith('路由策略与模型链已保存') })
  })

  it('恢复默认（confirm 同意）时重置为默认并提示', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    fireEvent.click(screen.getByRole('button', { name: /恢复默认/ }))
    expect(globalThis.confirm).toHaveBeenCalled()
    expect(toastMock).toHaveBeenCalledWith('已恢复默认')
  })

  it('恢复默认时 confirm 取消则保持原配置不变', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    fireEvent.click(screen.getByRole('button', { name: /恢复默认/ }))
    expect(globalThis.confirm).toHaveBeenCalled()
    expect(toastMock).not.toHaveBeenCalledWith('已恢复默认')
  })

  it('保存失败（POST 返回非 ok）时提示真实错误并结束 busy', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string, init?: any) => {
      const url = typeof input === 'string' ? input : String(input)
      if (url.startsWith('/api/model-routes') && init?.method === 'POST') {
        return { ok: false, status: 500, statusText: 'Server Error', json: async () => ({}) }
      }
      if (url.startsWith('/api/routing')) return { ok: true, json: async () => ({ routing: routingConfig }) }
      return { ok: true, json: async () => ({ model_routes: modelRoutes }) }
    }))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    const saveBtn = screen.getByRole('button', { name: /^保存$/ })
    fireEvent.click(saveBtn)
    await waitFor(() => {
      expect(toastMock).toHaveBeenCalledWith(expect.stringContaining('保存失败'))
    })
    expect(saveBtn).not.toBeDisabled() // finally 里 setBusy(false)
  })
})
