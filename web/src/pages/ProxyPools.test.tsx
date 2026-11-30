import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, act, waitFor, within } from '@testing-library/react'
import ProxyPools from '@/pages/ProxyPools'

// 页面里 toast() 只是通知，替换成 spy 以便断言校验失败/保存更新/删除等分支
const { toastMock } = vi.hoisted(() => ({ toastMock: vi.fn() }))
vi.mock('@/components/Toast', () => ({ toast: toastMock, default: () => null }))

/**
 * 该页没有 fetch 调用：数据来自页面内 DEFAULT_POOLS 示例常量。
 * 仍按规范 stub 一个按 URL 分发的 fetch（不会被调用），确保测试环境与其它页一致。
 */
function stubFetch() {
  const routes: Record<string, unknown> = {
    '/api/proxy-pools': { ok: true, pools: [] },
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('ProxyPools（代理池页）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    vi.useRealTimers()
    toastMock.mockClear()
  })
  afterEach(() => { vi.useRealTimers() })

  it('渲染示例池真数据（名称/URL/类型/状态徽标）', async () => {
    stubFetch()
    render(<ProxyPools />)

    expect(await screen.findByRole('heading', { name: '代理池' })).toBeInTheDocument()
    expect(screen.getByText('家里 Clash')).toBeInTheDocument()
    expect(screen.getByText('服务器代理')).toBeInTheDocument()
    expect(screen.getByText('备用（失效）')).toBeInTheDocument()
    expect(screen.getByText('http://127.0.0.1:7890')).toBeInTheDocument()
    expect(screen.getByText('socks5://192.168.31.12:1080')).toBeInTheDocument()
    expect(screen.getByText('严格')).toBeInTheDocument()
    expect(screen.getAllByText('可用').length).toBeGreaterThan(0)
    expect(screen.getByText('未测')).toBeInTheDocument()
    expect(screen.getAllByText('失效').length).toBeGreaterThan(0)
    expect(screen.getByText('3 池')).toBeInTheDocument()
    expect(screen.getByText('2 启用')).toBeInTheDocument()
  })

  it('删空所有池后显示空态，不造假数据', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    expect(screen.queryByText(/还没有代理池/)).not.toBeInTheDocument()
    for (let i = 0; i < 3; i++) {
      fireEvent.click(screen.getAllByTitle('删除')[0])
    }
    expect(screen.getByText(/还没有代理池/)).toBeInTheDocument()
    expect(screen.getByText('0 池')).toBeInTheDocument()
    expect(screen.queryByText('家里 Clash')).not.toBeInTheDocument()
  })

  it('新建代理池：填写池名和 URL 后保存，列表与计数更新', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    fireEvent.click(screen.getByRole('button', { name: /新建代理池/ }))
    expect(screen.getByRole('heading', { name: '新建代理池' })).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('如 家里 Clash'), { target: { value: '测试代理池' } })
    fireEvent.change(screen.getByPlaceholderText('http://127.0.0.1:7890 或 socks5://...'), {
      target: { value: 'http://10.0.0.9:8080' },
    })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    expect(screen.getByText('测试代理池')).toBeInTheDocument()
    expect(screen.getByText('http://10.0.0.9:8080')).toBeInTheDocument()
    expect(screen.getByText('4 池')).toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: '新建代理池' })).not.toBeInTheDocument()
  })

  it('测试按钮（600ms 模拟探测）把未测池标记为可用', async () => {
    stubFetch()
    vi.useFakeTimers()
    render(<ProxyPools />)
    // fake timers 下不能用 findBy*（其内部 waitFor 依赖真实定时器），渲染是同步的
    screen.getByRole('heading', { name: '代理池' })

    const name = screen.getByText('服务器代理')
    const row = name.parentElement!.parentElement!.parentElement!
    expect(within(row).getByText('未测')).toBeInTheDocument()

    const testBtn = within(row).getByRole('button', { name: '测试' })
    fireEvent.click(testBtn)
    await act(async () => { vi.advanceTimersByTime(600) })

    expect(within(row).getByText('可用')).toBeInTheDocument()
    expect(within(row).queryByText('未测')).not.toBeInTheDocument()
  })

  it('保存时池名或 URL 为空会校验失败并保持弹窗打开', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    fireEvent.click(screen.getByRole('button', { name: /新建代理池/ }))
    // 两项都空：命中 !name.trim() 的左侧
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(toastMock).toHaveBeenCalledWith('请填池名和代理 URL')
    expect(screen.getByRole('heading', { name: '新建代理池' })).toBeInTheDocument()
    expect(screen.getByText('3 池')).toBeInTheDocument()

    // 仅填池名、URL 为空：命中 || 的右侧
    toastMock.mockClear()
    fireEvent.change(screen.getByPlaceholderText('如 家里 Clash'), { target: { value: '只有名字' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(toastMock).toHaveBeenCalledWith('请填池名和代理 URL')
    expect(screen.getByRole('heading', { name: '新建代理池' })).toBeInTheDocument()
  })

  it('编辑已有池：弹窗标题为编辑，可改类型/严格模式，保存走更新分支', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    const row = screen.getByText('家里 Clash').parentElement!.parentElement!.parentElement!
    fireEvent.click(within(row).getByTitle('编辑'))
    // pools.some(id 命中) → 编辑态标题（条件渲染另一侧）
    expect(screen.getByRole('heading', { name: '编辑代理池' })).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('如 家里 Clash'), { target: { value: '家里 Clash 2' } })
    const typeSelect = screen.getAllByRole('combobox')[0]
    fireEvent.change(typeSelect, { target: { value: 'socks5' } })
    expect(typeSelect).toHaveValue('socks5')
    const strict = screen.getByRole('checkbox')
    expect(strict).not.toBeChecked()
    fireEvent.click(strict)
    expect(strict).toBeChecked()

    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(toastMock).toHaveBeenCalledWith('代理池已更新')
    const updatedRow = screen.getByText('家里 Clash 2').parentElement!.parentElement!.parentElement!
    expect(within(updatedRow).getByText('socks5')).toBeInTheDocument()
    expect(within(updatedRow).getByText('严格')).toBeInTheDocument()
    expect(screen.getByText('3 池')).toBeInTheDocument() // 更新而非新增
    expect(screen.queryByRole('heading', { name: '编辑代理池' })).not.toBeInTheDocument()
  })

  it('确认删除取消时池列表与计数不变', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(screen.getByText('3 池')).toBeInTheDocument()
    expect(screen.getByText('家里 Clash')).toBeInTheDocument()
    expect(toastMock).not.toHaveBeenCalledWith('已删除')
  })

  it('启停按钮切换 isActive 并更新启用计数', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    expect(screen.getByText('2 启用')).toBeInTheDocument()
    let row = screen.getByText('家里 Clash').parentElement!.parentElement!.parentElement!
    fireEvent.click(within(row).getByTitle('停用'))
    expect(screen.getByText('1 启用')).toBeInTheDocument()
    row = screen.getByText('家里 Clash').parentElement!.parentElement!.parentElement!
    expect(within(row).getByTitle('启用')).toBeInTheDocument()

    // 反向再切一次：停用的池重新启用
    fireEvent.click(within(row).getByTitle('启用'))
    expect(screen.getByText('2 启用')).toBeInTheDocument()
  })

  it('弹窗可通过 ✕、取消按钮和点击遮罩三种方式关闭', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    fireEvent.click(screen.getByRole('button', { name: /新建代理池/ }))
    fireEvent.click(screen.getByRole('button', { name: '✕' }))
    expect(screen.queryByRole('heading', { name: '新建代理池' })).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /新建代理池/ }))
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByRole('heading', { name: '新建代理池' })).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /新建代理池/ }))
    const overlay = screen.getByRole('heading', { name: '新建代理池' })
      .parentElement!.parentElement!.parentElement!
    fireEvent.click(overlay)
    expect(screen.queryByRole('heading', { name: '新建代理池' })).not.toBeInTheDocument()
  })

  it('探测抛错时把池标记为失效（catch 分支）', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    const row = screen.getByText('服务器代理').parentElement!.parentElement!.parentElement!
    // 让该次探测的 setTimeout 抛错 → Promise reject → 命中 testPool 的 catch
    vi.spyOn(window, 'setTimeout').mockImplementationOnce(() => { throw new Error('probe failed') })
    fireEvent.click(within(row).getByRole('button', { name: '测试' }))

    await waitFor(() => {
      expect(within(row).getByText('失效')).toBeInTheDocument()
    })
    expect(within(row).getByRole('button', { name: '测试' })).not.toBeDisabled()
  })

  it('重置示例按钮恢复被删除的池', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<ProxyPools />)
    await screen.findByRole('heading', { name: '代理池' })

    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(screen.getByText('2 池')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '重置示例' }))
    expect(screen.getByText('3 池')).toBeInTheDocument()
    expect(screen.getByText('家里 Clash')).toBeInTheDocument()
  })
})
