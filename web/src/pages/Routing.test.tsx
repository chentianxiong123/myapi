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
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); toastMock.mockClear() })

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

  it('API 成功但缺少 routing 字段时回退默认配置', async () => {
    stubFetch({ '/api/routing': {} })
    render(<Routing />)

    expect(await screen.findByRole('heading', { name: '路由策略' })).toBeInTheDocument()
    // data.routing 为空 → 走 `|| DEFAULT_ROUTING_CONFIG` 的另一侧
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).toBeChecked()
    fireEvent.click(screen.getByRole('button', { name: /高级设置/ }))
    expect(screen.getAllByRole('spinbutton')[0]).toHaveValue(60)
  })

  it('恢复默认时 confirm 取消则保持原配置不变', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    // mock 配置里 enabled = false，取消后不能被重置成默认的 true
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).not.toBeChecked()
    fireEvent.click(screen.getByRole('button', { name: /恢复默认/ }))
    expect(screen.getByRole('checkbox', { name: /Auto 自动路由/ })).not.toBeChecked()
    expect(toastMock).not.toHaveBeenCalledWith('已恢复默认')
  })

  it('保存失败（POST 返回非 ok）时提示后端未实现并结束 busy', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string, init?: any) => {
      const url = typeof input === 'string' ? input : String(input)
      if (url.startsWith('/api/routing') && init?.method === 'POST') {
        return { ok: false, status: 500, statusText: 'Server Error', json: async () => ({}) }
      }
      return { ok: true, json: async () => ({ routing: routingConfig }) }
    }))
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    const saveBtn = screen.getByRole('button', { name: /^保存$/ })
    fireEvent.click(saveBtn)
    await waitFor(() => {
      expect(toastMock).toHaveBeenCalledWith('后端未实现，仅本地保存')
    })
    expect(saveBtn).not.toBeDisabled() // finally 里 setBusy(false)
  })

  it('高级设置所有控件可编辑，数字输入边界值 0 触发默认值回退', async () => {
    stubFetch()
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    // 头部 Auto 开关（updateNested 的另一处调用）
    const autoTop = screen.getByRole('checkbox', { name: /Auto 自动路由/ })
    expect(autoTop).not.toBeChecked()
    fireEvent.click(autoTop)
    expect(autoTop).toBeChecked()

    fireEvent.click(screen.getByRole('button', { name: /高级设置/ }))
    const selects = screen.getAllByRole('combobox')
    const nums = screen.getAllByRole('spinbutton')
    expect(selects).toHaveLength(3)
    expect(nums).toHaveLength(10)

    // ① 路由策略 select（update）+ 延迟窗口（合法值 / 边界 0 回退 60）
    fireEvent.change(selects[0], { target: { value: 'latency-based' } })
    expect(selects[0]).toHaveValue('latency-based')
    fireEvent.change(nums[0], { target: { value: '77' } })
    expect(nums[0]).toHaveValue(77)
    fireEvent.change(nums[0], { target: { value: '0' } })
    expect(nums[0]).toHaveValue(60)

    // ② 黏性路由：先启用才能改 granularity / ttl（disabled 另一侧）
    const sticky = screen.getByRole('checkbox', { name: /启用（同会话命中上游 prompt cache）/ })
    expect(sticky).not.toBeChecked()
    expect(selects[1]).toBeDisabled()
    expect(nums[1]).toBeDisabled()
    fireEvent.click(sticky)
    expect(sticky).toBeChecked()
    expect(selects[1]).not.toBeDisabled()
    expect(nums[1]).not.toBeDisabled()
    fireEvent.change(selects[1], { target: { value: 'continuity' } })
    expect(selects[1]).toHaveValue('continuity')
    fireEvent.change(nums[1], { target: { value: '123' } })
    expect(nums[1]).toHaveValue(123)
    fireEvent.change(nums[1], { target: { value: '0' } })
    expect(nums[1]).toHaveValue(300)

    // ③ 熔断器 5 个数字：合法值 + 边界 0 回退
    const cbDefaults = [5, 50, 5, 30, 3]
    for (let idx = 2; idx <= 6; idx++) {
      fireEvent.change(nums[idx], { target: { value: '11' } })
      expect(nums[idx]).toHaveValue(11)
      fireEvent.change(nums[idx], { target: { value: '0' } })
      expect(nums[idx]).toHaveValue(cbDefaults[idx - 2])
    }

    // ④ 超时 3 个数字：合法值 + 边界 0 回退
    const timeoutDefaults = [30, 60, 120]
    for (let idx = 7; idx <= 9; idx++) {
      fireEvent.change(nums[idx], { target: { value: '22' } })
      expect(nums[idx]).toHaveValue(22)
      fireEvent.change(nums[idx], { target: { value: '0' } })
      expect(nums[idx]).toHaveValue(timeoutDefaults[idx - 7])
    }

    // ⑤ 全挂兜底 select + Auto capability 匹配
    fireEvent.change(selects[2], { target: { value: 'keep-all' } })
    expect(selects[2]).toHaveValue('keep-all')
    const cap = screen.getByRole('checkbox', { name: /Auto capability 匹配/ })
    expect(cap).toBeChecked()
    fireEvent.click(cap)
    expect(cap).not.toBeChecked()
  })

  it('StatusBar 的清空日志按钮可点击（onClear 回调）', async () => {
    stubFetch()
    render(<Routing />)
    await screen.findByRole('heading', { name: '路由策略' })

    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
  })
})
