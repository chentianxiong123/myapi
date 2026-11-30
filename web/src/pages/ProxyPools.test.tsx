import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, within } from '@testing-library/react'
import ProxyPools from '@/pages/ProxyPools'

// 页面里 toast() 只是通知，替换成 spy 以便断言加载失败/探测不支持/保存校验等分支
const { toastMock } = vi.hoisted(() => ({ toastMock: vi.fn() }))
vi.mock('@/components/Toast', () => ({ toast: toastMock, default: () => null }))

/** 后端 /api/proxypools 的真实响应字段是 proxy_pools */
const API_POOLS = [
  { id: 'api-1', name: 'API池A', proxyUrl: 'http://10.0.0.1:7890', type: 'http', isActive: true, strictProxy: false, testStatus: 'ok' },
  { id: 'api-2', name: 'API池B', proxyUrl: 'socks5://10.0.0.2:1080', type: 'socks5', isActive: true, strictProxy: true, testStatus: 'unknown' },
  { id: 'api-3', name: 'API池C', proxyUrl: 'http://10.0.0.3:8080', type: 'http', isActive: false, strictProxy: false, testStatus: 'fail' },
]

function stubFetch(overrides: Record<string, unknown> = {}, opts: { throw?: boolean } = {}) {
  const routes: Record<string, unknown> = {
    '/api/proxypools': { proxy_pools: structuredClone(API_POOLS) },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    if (opts.throw) throw new Error('offline')
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => structuredClone(routes[key]) }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

function rowOf(name: string): HTMLElement {
  return screen.getByText(name).parentElement!.parentElement!.parentElement!
}

describe('ProxyPools（代理池页，只展示 API 真实数据）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    toastMock.mockClear()
  })
  afterEach(() => { vi.useRealTimers() })

  it('渲染 /api/proxypools 真数据（proxy_pools 字段：名称/URL/类型/状态徽标）', async () => {
    stubFetch()
    render(<ProxyPools />)

    expect(await screen.findByText('API池A')).toBeInTheDocument()
    expect(screen.getByText('API池B')).toBeInTheDocument()
    expect(screen.getByText('API池C')).toBeInTheDocument()
    expect(screen.getByText('http://10.0.0.1:7890')).toBeInTheDocument()
    expect(screen.getByText('socks5://10.0.0.2:1080')).toBeInTheDocument()
    expect(screen.getByText('严格')).toBeInTheDocument()
    expect(screen.getAllByText('可用').length).toBeGreaterThan(0)
    expect(screen.getByText('未测')).toBeInTheDocument()
    expect(screen.getAllByText('失效').length).toBeGreaterThan(0)
    expect(screen.getByText('3 池')).toBeInTheDocument()
    expect(screen.getByText('2 启用')).toBeInTheDocument()
    // 页面内置示例池已删除，不应出现
    expect(screen.queryByText('家里 Clash')).not.toBeInTheDocument()
    expect(screen.queryByText('服务器代理')).not.toBeInTheDocument()
    expect(screen.queryByText('备用（失效）')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '重置示例' })).not.toBeInTheDocument()
  })

  it('兼容旧字段 pools：后端只返回 pools 时也能加载', async () => {
    stubFetch({ '/api/proxypools': { pools: [API_POOLS[0]] } })
    render(<ProxyPools />)
    expect(await screen.findByText('API池A')).toBeInTheDocument()
    expect(screen.getByText('1 池')).toBeInTheDocument()
  })

  it('API 空响应/失败时显示诚实空态，不造假数据', async () => {
    stubFetch({ '/api/proxypools': { ok: false, error: 'backend down' } })
    render(<ProxyPools />)
    expect(await screen.findByText(/还没有代理池/)).toBeInTheDocument()
    expect(screen.getByText('0 池')).toBeInTheDocument()
    expect(screen.getByText('0 启用')).toBeInTheDocument()
    expect(screen.queryByText('API池A')).not.toBeInTheDocument()
    expect(screen.queryByText('家里 Clash')).not.toBeInTheDocument()
  })

  it('fetch 抛错时保持空态并提示真实错误', async () => {
    stubFetch({}, { throw: true })
    render(<ProxyPools />)
    expect(await screen.findByText(/还没有代理池/)).toBeInTheDocument()
    expect(screen.getByText('0 池')).toBeInTheDocument()
    expect(toastMock).toHaveBeenCalledWith('加载代理池失败：offline')
  })

  it('删空所有 API 池后显示空态', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<ProxyPools />)
    await screen.findByText('API池A')

    expect(screen.queryByText(/还没有代理池/)).not.toBeInTheDocument()
    for (let i = 0; i < 3; i++) {
      fireEvent.click(screen.getAllByTitle('删除')[0])
    }
    expect(screen.getByText(/还没有代理池/)).toBeInTheDocument()
    expect(screen.getByText('0 池')).toBeInTheDocument()
    expect(screen.queryByText('API池A')).not.toBeInTheDocument()
  })

  it('新建代理池：填写池名和 URL 后保存，列表与计数更新', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByText('API池A')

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

  it('测试按钮：后端无探测接口，提示需后端支持且不伪造成功', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByText('API池B')

    const row = rowOf('API池B')
    expect(within(row).getByText('未测')).toBeInTheDocument()
    fireEvent.click(within(row).getByRole('button', { name: '测试' }))

    expect(toastMock).toHaveBeenCalledWith(
      expect.stringContaining('API池B：探测需后端支持'),
    )
    // 状态保持 unknown：没有 setTimeout 造假、也没有假的成功提示
    expect(within(row).getByText('未测')).toBeInTheDocument()
    expect(within(row).queryByText('可用')).not.toBeInTheDocument()
    expect(toastMock).not.toHaveBeenCalledWith(expect.stringContaining('代理可用'))
  })

  it('保存时池名或 URL 为空会校验失败并保持弹窗打开', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByText('API池A')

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
    await screen.findByText('API池A')

    fireEvent.click(within(rowOf('API池A')).getByTitle('编辑'))
    // pools.some(id 命中) → 编辑态标题（条件渲染另一侧）
    expect(screen.getByRole('heading', { name: '编辑代理池' })).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('如 家里 Clash'), { target: { value: 'API池A-改' } })
    const typeSelect = screen.getAllByRole('combobox')[0]
    fireEvent.change(typeSelect, { target: { value: 'socks5' } })
    expect(typeSelect).toHaveValue('socks5')
    const strict = screen.getByRole('checkbox')
    expect(strict).not.toBeChecked()
    fireEvent.click(strict)
    expect(strict).toBeChecked()

    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(toastMock).toHaveBeenCalledWith('代理池已更新')
    const updatedRow = rowOf('API池A-改')
    expect(within(updatedRow).getByText('socks5')).toBeInTheDocument()
    expect(within(updatedRow).getByText('严格')).toBeInTheDocument()
    expect(screen.getByText('3 池')).toBeInTheDocument() // 更新而非新增
    expect(screen.queryByRole('heading', { name: '编辑代理池' })).not.toBeInTheDocument()
  })

  it('确认删除取消时池列表与计数不变', async () => {
    stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<ProxyPools />)
    await screen.findByText('API池A')

    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(screen.getByText('3 池')).toBeInTheDocument()
    expect(screen.getByText('API池A')).toBeInTheDocument()
    expect(toastMock).not.toHaveBeenCalledWith('已删除')
  })

  it('启停按钮切换 isActive 并更新启用计数', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByText('API池A')

    expect(screen.getByText('2 启用')).toBeInTheDocument()
    let row = rowOf('API池A')
    fireEvent.click(within(row).getByTitle('停用'))
    expect(screen.getByText('1 启用')).toBeInTheDocument()
    row = rowOf('API池A')
    expect(within(row).getByTitle('启用')).toBeInTheDocument()

    // 反向再切一次：停用的池重新启用
    fireEvent.click(within(row).getByTitle('启用'))
    expect(screen.getByText('2 启用')).toBeInTheDocument()
  })

  it('弹窗可通过 ✕、取消按钮和点击遮罩三种方式关闭', async () => {
    stubFetch()
    render(<ProxyPools />)
    await screen.findByText('API池A')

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
})
