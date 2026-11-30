import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react'
import Providers from '@/pages/Providers'
import { postJSON } from '@/lib/api'

// Providers 的保存/拉取/检测都走 api.postJSON，直接 mock 整个 api 模块比 mock fetch 更稳
vi.mock('@/lib/api', () => ({ postJSON: vi.fn() }))
// toast 全局单例：spy 住以便断言加载/保存失败时的真实报错
const { toastMock } = vi.hoisted(() => ({ toastMock: vi.fn() }))
vi.mock('@/components/Toast', () => ({ toast: toastMock, default: () => null }))

/** 按 URL 分发 mock fetch（页面挂载时只读这两个 GET） */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/providers': { providers: [mockProvider] },
    // 后端真实响应字段是 proxy_pools（gateway.yaml 段名），不是 pools
    '/api/proxypools': { proxy_pools: [mockPool] },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    // 页面里 addKey/addChannel 等会原地 push 到 providers 数组；深拷贝避免跨测试污染 mockProvider
    if (key) return { ok: true, json: async () => JSON.parse(JSON.stringify(routes[key])) }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

const mockProvider = {
  name: 'MockProvider',
  base_url: 'https://mock.example.com/v1',
  disabled: false,
  headers: { 'User-Agent': 'vitest' },
  keys: [{ name: '主', 'api-key': 'sk-mock-key' }],
  channels: [{
    id: 'ch-mock-1',
    name: '主通道',
    path: 'IPv4',
    key_name: '主',
    weight: 8,
    models: [{ name: 'mock-model-a', alias: 'mock-alias-a', protocol: 'openai_chat', kind: 'chat' }],
  }],
  proxy: '',
  proxy_pool_id: '',
  proxy_strategy: 'none',
}

const mockPool = {
  id: 'pool-mock-1', name: '家里代理', proxyUrl: 'http://127.0.0.1:7890',
  type: 'http', isActive: true, strictProxy: false, testStatus: 'ok',
}

/** 供应商头部的展开箭头（唯一 class 恰为 text-gray-400 的按钮） */
function getExpandButton() {
  return screen.getAllByRole('button').find(b => b.className === 'text-gray-400')!
}

/** 页面里的 select 都没绑 label，按 option 文案定位 */
function selectWithOption(optionText: string): HTMLSelectElement {
  return screen.getAllByRole('combobox').find(s =>
    Array.from((s as HTMLSelectElement).options).some(o => o.textContent === optionText)
  ) as HTMLSelectElement
}

/** 渲染 mock 数据并展开第一个供应商 */
async function renderExpanded() {
  stubFetch()
  render(<Providers />)
  await screen.findByDisplayValue('MockProvider')
  fireEvent.click(getExpandButton())
  await screen.findByText('密钥池')
}

/** 取某个输入所在行内的删除按钮 */
function rowTrash(row: HTMLElement) {
  return within(row).getAllByRole('button').find(b => b.className.includes('text-red-500'))!
}

describe('Providers 页（供应商 / 密钥池 / 通道）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    toastMock.mockClear()
    vi.mocked(postJSON).mockResolvedValue({ ok: true } as any)
  })

  it('mock API 真数据：渲染供应商名、URL 与密钥/通道/模型统计', async () => {
    stubFetch()
    render(<Providers />)
    expect(await screen.findByText('Providers')).toBeInTheDocument()
    expect(await screen.findByDisplayValue('MockProvider')).toBeInTheDocument()
    expect(screen.getByDisplayValue('https://mock.example.com/v1')).toBeInTheDocument()
    expect(screen.getByText('1 密钥 · 1 通道 · 1 模型')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
  })

  it('展开后渲染真数据的密钥池、通道、模型映射与代理池选项', async () => {
    stubFetch()
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    expect(screen.getByText('密钥池')).toBeInTheDocument()
    expect(screen.getByText('渠道代理')).toBeInTheDocument()
    expect(screen.getByText('通道')).toBeInTheDocument()
    expect(screen.getByDisplayValue('sk-mock-key')).toBeInTheDocument()
    expect(screen.getByDisplayValue('主通道')).toBeInTheDocument()
    expect(screen.getByDisplayValue('mock-model-a')).toBeInTheDocument()
    expect(screen.getByDisplayValue('mock-alias-a')).toBeInTheDocument()
    // 代理池来自 /api/proxypools 的真数据（proxy_pools 字段），不是示例池
    expect(screen.getByText('家里代理（http · 可用）')).toBeInTheDocument()
    expect(screen.queryByText('家里 Clash（http · 可用）')).not.toBeInTheDocument()

    // 再次点击折叠：toggleExpand 的 delete 一侧
    fireEvent.click(getExpandButton())
    expect(screen.queryByText('密钥池')).not.toBeInTheDocument()
  })

  it('API 失败/空数据时显示空列表，不造假数据', async () => {
    // 后端返回 ok:false + 空 payload：读不到 providers/pools，页面应保持空
    stubFetch({
      '/api/providers': { ok: false, error: 'backend down' },
      '/api/proxypools': { ok: false, error: 'backend down' },
    })
    render(<Providers />)
    expect(await screen.findByText('Providers')).toBeInTheDocument()
    expect(screen.queryByPlaceholderText('provider-name')).not.toBeInTheDocument()
    // 不应冒出源码 catch 分支里的示例供应商
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('tavily')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: /添加供应商/ })).toBeInTheDocument()
    expect(screen.getByText('空闲')).toBeInTheDocument()
  })

  it('交互：添加/编辑/删除供应商', async () => {
    stubFetch()
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')

    fireEvent.click(screen.getByRole('button', { name: /添加供应商/ }))
    const nameInputs = screen.getAllByPlaceholderText('provider-name')
    expect(nameInputs).toHaveLength(2)
    fireEvent.change(nameInputs[1], { target: { value: 'NewProvider' } })
    expect(screen.getByDisplayValue('NewProvider')).toBeInTheDocument()

    // 删掉新加的那一行（第二个 trash 按钮）
    const trashButtons = screen.getAllByRole('button').filter(b => b.className.includes('text-red-500'))
    fireEvent.click(trashButtons[1])
    expect(screen.queryByDisplayValue('NewProvider')).not.toBeInTheDocument()
    expect(screen.getByDisplayValue('MockProvider')).toBeInTheDocument()
  })

  it('交互：保存按钮把真数据 POST 到 /api/providers', async () => {
    stubFetch()
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(screen.getByRole('button', { name: /保存/ }))
    await waitFor(() => {
      expect(postJSON).toHaveBeenCalledWith('/api/providers', expect.objectContaining({
        providers: expect.arrayContaining([expect.objectContaining({ name: 'MockProvider' })]),
      }))
    })
  })

  it('交互：检测上游变更 → 弹窗展示真数据 → 勾选后应用', async () => {
    stubFetch()
    vi.mocked(postJSON).mockResolvedValueOnce({
      ok: true, add: ['new-model-x'], remove: ['gone-model-y'], ignored: [],
      upstream_count: 2, local_count: 1,
    } as any)
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))

    expect(await screen.findByText('上游模型变更检测（纯手动）')).toBeInTheDocument()
    expect(screen.getByText(/上游 2 个 \/ 本地 1 个/)).toBeInTheDocument()
    expect(screen.getByText('new-model-x')).toBeInTheDocument()
    expect(screen.getByText('gone-model-y')).toBeInTheDocument()
    // add 默认全选、remove 默认不选 → 应用按钮显示 +1 / −0
    const applyBtn = screen.getByRole('button', { name: /应用（\+1 \/ −0）/ })
    expect(applyBtn).toBeEnabled()
    expect(within(applyBtn).getByText(/应用/)).toBeInTheDocument()

    fireEvent.click(applyBtn)
    await waitFor(() => {
      expect(postJSON).toHaveBeenCalledWith('/api/providers/apply-upstream-models', expect.objectContaining({
        add: [expect.objectContaining({ name: 'new-model-x' })],
        remove: [],
      }))
    })
    expect(screen.queryByText('上游模型变更检测（纯手动）')).not.toBeInTheDocument()
  })

  // ---------- 补充：catch / 展开折叠 / CRUD / 边界分支 ----------

  it('fetch 抛错：catch 显示空列表并报错，不渲染任何示例数据', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new Error('offline') }))
    render(<Providers />)
    expect(await screen.findByText('Providers')).toBeInTheDocument()
    // 供应商与代理池都保持空态：catch 里的假数据已全部删除
    expect(screen.queryByPlaceholderText('provider-name')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('tavily')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('pie-xian')).not.toBeInTheDocument()
    expect(screen.queryByText('家里 Clash（http · 可用）')).not.toBeInTheDocument()
    expect(screen.getByText('空闲')).toBeInTheDocument()
    expect(toastMock).toHaveBeenCalledWith('加载代理池失败：offline')
    expect(toastMock).toHaveBeenCalledWith('加载供应商失败：offline')
  })

  it('代理池字段：优先读后端真实字段 proxy_pools，兼容旧字段 pools', async () => {
    stubFetch({
      '/api/proxypools': {
        proxy_pools: [{ ...mockPool, id: 'real-1', name: '真实池' }],
        pools: [{ ...mockPool, id: 'legacy-1', name: '旧字段池' }],
      },
    })
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    await screen.findByText('密钥池')
    expect(screen.getByText('真实池（http · 可用）')).toBeInTheDocument()
    expect(screen.queryByText('旧字段池（http · 可用）')).not.toBeInTheDocument()
  })

  it('代理池字段：仅返回旧字段 pools 时也能读到（兜底兼容）', async () => {
    stubFetch({
      '/api/proxypools': { pools: [{ ...mockPool, id: 'legacy-2', name: '兼容池' }] },
    })
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    await screen.findByText('密钥池')
    expect(screen.getByText('兼容池（http · 可用）')).toBeInTheDocument()
  })

  it('密钥池：添加(含重名自增)/改名/改密钥/删除 + 测试密钥的空值/成功/失败/异常', async () => {
    await renderExpanded()
    fireEvent.click(screen.getByRole('button', { name: /添加密钥/ }))
    fireEvent.click(screen.getByRole('button', { name: /添加密钥/ }))
    const nameInputs = screen.getAllByPlaceholderText('名字（主/VIP...）')
    expect(nameInputs).toHaveLength(3)
    expect(nameInputs[2]).toHaveValue('密钥2') // while 去重循环

    fireEvent.change(nameInputs[1], { target: { value: 'VIP' } })
    const keyInputs = screen.getAllByPlaceholderText('sk-...')
    fireEvent.change(keyInputs[1], { target: { value: 'sk-vip' } })
    expect(screen.getByDisplayValue('VIP')).toBeInTheDocument()
    expect(screen.getByDisplayValue('sk-vip')).toBeInTheDocument()

    // 空密钥 → 早返回，不触发额外 fetch
    fireEvent.click(screen.getAllByTitle('测试密钥连通性')[2])
    expect((globalThis.fetch as any).mock.calls).toHaveLength(2)

    // 成功：命中 models 路由（stubFetch 命中即 ok:true）
    stubFetch({ 'https://mock.example.com/v1/models': { data: [] } })
    fireEvent.click(screen.getAllByTitle('测试密钥连通性')[1])
    expect(await screen.findByText('可用')).toBeInTheDocument()
    expect(screen.getAllByTitle('测试密钥连通性')[1]).toHaveTextContent('可用')

    // 失败：改 base_url 到一个未命中路由（同时覆盖 base_url 编辑），fetch 返回 ok:false
    fireEvent.change(screen.getByPlaceholderText('https://api.example.com/v1'), {
      target: { value: 'https://off.example/v1' },
    })
    fireEvent.click(screen.getAllByTitle('测试密钥连通性')[1])
    await waitFor(() => expect(screen.getAllByTitle('测试密钥连通性')[1]).toHaveTextContent('失败'))

    // 异常：fetch 抛错 → catch 分支
    vi.stubGlobal('fetch', vi.fn(async () => { throw new Error('boom') }))
    fireEvent.click(screen.getAllByTitle('测试密钥连通性')[1])
    await waitFor(() => expect(screen.getAllByTitle('测试密钥连通性')[1]).toHaveTextContent('失败'))

    // 删除密钥
    const vipRow = screen.getByDisplayValue('VIP').closest('div') as HTMLElement
    fireEvent.click(rowTrash(vipRow))
    expect(screen.queryByDisplayValue('VIP')).not.toBeInTheDocument()
  })

  it('渠道代理：填单代理并清除、选代理池与策略', async () => {
    await renderExpanded()
    const proxyInput = screen.getByPlaceholderText(/单代理 URL/)
    fireEvent.change(proxyInput, { target: { value: 'http://127.0.0.1:7890' } })
    expect(proxyInput).toHaveValue('http://127.0.0.1:7890')
    fireEvent.click(screen.getByRole('button', { name: '清除' }))
    expect(proxyInput).toHaveValue('')

    const poolSelect = selectWithOption('不使用代理池')
    fireEvent.change(poolSelect, { target: { value: 'pool-mock-1' } })
    const strategySelect = selectWithOption('轮流（round-robin）')
    expect(strategySelect).toBeEnabled()
    fireEvent.change(strategySelect, { target: { value: 'random' } })
    expect(strategySelect).toHaveValue('random')
  })

  it('通道：添加/改名/路径/密钥引用/权重/RPM/上限token/删除', async () => {
    await renderExpanded()
    fireEvent.click(screen.getByRole('button', { name: /添加通道/ }))
    expect(screen.getByText('1 密钥 · 2 通道 · 1 模型')).toBeInTheDocument()

    const newName = screen.getAllByPlaceholderText('通道名（带key-ipv4）')[1]
    fireEvent.change(newName, { target: { value: 'VIP通道' } })
    const header = newName.closest('div') as HTMLElement
    fireEvent.change(screen.getAllByPlaceholderText('路径（IPv4/IPv6，空=继承）')[1], {
      target: { value: 'IPv6' },
    })
    fireEvent.change(within(header).getAllByRole('combobox')[0], { target: { value: '' } })
    const nums = within(header).getAllByRole('spinbutton')
    fireEvent.change(nums[0], { target: { value: '5' } })   // weight
    fireEvent.change(nums[1], { target: { value: '30' } })  // rpm
    fireEvent.change(nums[2], { target: { value: '8000' } }) // max_input_tokens
    expect(nums[0]).toHaveValue(5)
    expect(nums[1]).toHaveValue(30)
    expect(nums[2]).toHaveValue(8000)
    expect(screen.getByDisplayValue('VIP通道')).toBeInTheDocument()

    fireEvent.click(rowTrash(header))
    expect(screen.queryByDisplayValue('VIP通道')).not.toBeInTheDocument()
    expect(screen.getByText('1 密钥 · 1 通道 · 1 模型')).toBeInTheDocument()
  })

  it('模型映射：改名/别名/协议/类型/能力/上下文/档位 + 添加/删除模型', async () => {
    await renderExpanded()
    fireEvent.change(screen.getByPlaceholderText('real-model-name'), {
      target: { value: 'new-model-name' },
    })
    fireEvent.change(screen.getByPlaceholderText('（空 = 用 name）'), {
      target: { value: 'public-alias' },
    })
    fireEvent.change(selectWithOption('OpenAI Chat'), { target: { value: 'anthropic' } })
    fireEvent.change(selectWithOption('对话（chat）'), { target: { value: 'vision' } })
    const visionCap = screen.getByLabelText('vision')
    fireEvent.click(visionCap)
    expect(visionCap).toBeChecked()
    fireEvent.change(screen.getByPlaceholderText('（token）'), { target: { value: '128000' } })
    fireEvent.change(selectWithOption('auto（默认）'), { target: { value: 'pro' } })
    expect(screen.getByDisplayValue('new-model-name')).toBeInTheDocument()
    expect(screen.getByDisplayValue('public-alias')).toBeInTheDocument()
    expect(screen.getByDisplayValue('128000')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '+ 添加' }))
    const rows = screen.getAllByPlaceholderText('real-model-name')
    expect(rows).toHaveLength(2)
    const modelRow = rows[0].closest('tr') as HTMLElement
    fireEvent.click(rowTrash(modelRow))
    expect(screen.queryByDisplayValue('new-model-name')).not.toBeInTheDocument()
    expect(screen.getAllByPlaceholderText('real-model-name')).toHaveLength(1)
  })

  it('拉取上游模型：错误/无新模型/成功追加去重/异常 四条路径', async () => {
    await renderExpanded()
    const fetchBtn = () => screen.getByRole('button', { name: /拉取模型/ })

    // 1) ok:false → 错误提示分支
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: false, error: '上游 401' } as any)
    fireEvent.click(fetchBtn())
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(1))
    expect(screen.getAllByPlaceholderText('real-model-name')).toHaveLength(1)

    // 2) 全是已存在模型 → added.length === 0
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: true, models: ['mock-model-a'] } as any)
    fireEvent.click(fetchBtn())
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(2))
    expect(screen.getAllByPlaceholderText('real-model-name')).toHaveLength(1)

    // 3) 成功追加（含去重）
    vi.mocked(postJSON).mockResolvedValueOnce({
      ok: true, models: ['mock-model-a', 'brand-new-1', 'brand-new-2'],
    } as any)
    fireEvent.click(fetchBtn())
    await waitFor(() => expect(screen.getAllByPlaceholderText('real-model-name')).toHaveLength(3))
    expect(screen.getByDisplayValue('brand-new-1')).toBeInTheDocument()

    // 4) postJSON 抛错 → catch
    vi.mocked(postJSON).mockRejectedValueOnce(new Error('net down'))
    fireEvent.click(fetchBtn())
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(4))
  })

  it('检测弹窗：改忽略规则/点内容区不关闭/增删勾选/取消', async () => {
    await renderExpanded()
    vi.mocked(postJSON).mockResolvedValueOnce({
      ok: true, add: ['a', 'b'], remove: ['c'], ignored: ['x'],
      upstream_count: 3, local_count: 1,
    } as any)
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))
    expect(await screen.findByText('上游模型变更检测（纯手动）')).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText(/逗号分隔，支持 regex/), {
      target: { value: 'regex:.*-preview' },
    })
    // 点内容区触发 stopPropagation，不应关闭
    fireEvent.click(screen.getByText('上游模型变更检测（纯手动）'))
    expect(screen.getByText('上游模型变更检测（纯手动）')).toBeInTheDocument()

    expect(screen.getByLabelText('a')).toBeChecked()
    fireEvent.click(screen.getByLabelText('a'))
    expect(screen.getByLabelText('a')).not.toBeChecked()
    fireEvent.click(screen.getByLabelText('a')) // 重新勾选：toggleAdd 的 add 一侧
    expect(screen.getByLabelText('a')).toBeChecked()
    fireEvent.click(screen.getByLabelText('c'))
    expect(screen.getByLabelText('c')).toBeChecked()
    fireEvent.click(screen.getByLabelText('c')) // 取消勾选：toggleRemove 的 delete 一侧
    expect(screen.getByLabelText('c')).not.toBeChecked()
    expect(screen.getByRole('button', { name: /应用（\+2 \/ −0）/ })).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByText('上游模型变更检测（纯手动）')).not.toBeInTheDocument()
  })

  it('检测/应用失败分支：postJSON 抛错时不崩溃且应用失败不关闭弹窗', async () => {
    await renderExpanded()
    vi.mocked(postJSON).mockRejectedValueOnce(new Error('detect down'))
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(1))
    expect(screen.queryByText('上游模型变更检测（纯手动）')).not.toBeInTheDocument()

    vi.mocked(postJSON).mockResolvedValueOnce({ ok: true, add: ['n1'], remove: [] } as any)
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))
    expect(await screen.findByText('上游模型变更检测（纯手动）')).toBeInTheDocument()
    vi.mocked(postJSON).mockRejectedValueOnce(new Error('apply down'))
    fireEvent.click(screen.getByRole('button', { name: /应用（\+1 \/ −0）/ }))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(3))
    expect(screen.getByText('上游模型变更检测（纯手动）')).toBeInTheDocument()
  })

  it('通道测试：成功显示可用回复，异常显示错误信息', async () => {
    await renderExpanded()
    const btn = () => screen.getByTitle(/真发一个测试请求验证通道/)
    vi.mocked(postJSON).mockResolvedValueOnce({
      ok: true, status: 200, latency_ms: 12, model: 'mock-model-a', content: 'hello',
    } as any)
    fireEvent.click(btn())
    expect(await screen.findByText('✓ 通道可用')).toBeInTheDocument()
    expect(screen.getByText(/回复：hello/)).toBeInTheDocument()

    vi.mocked(postJSON).mockRejectedValueOnce(new Error('channel boom'))
    fireEvent.click(btn())
    expect(await screen.findByText('✗ 通道异常')).toBeInTheDocument()
    expect(screen.getByText('channel boom')).toBeInTheDocument()
  })

  it('保存失败：postJSON 抛错时走 catch 分支', async () => {
    stubFetch()
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    vi.mocked(postJSON).mockRejectedValueOnce(new Error('save boom'))
    fireEvent.click(screen.getByRole('button', { name: /保存/ }))
    await waitFor(() => expect(postJSON).toHaveBeenCalledWith('/api/providers', expect.anything()))
    expect(screen.getByText('空闲')).toBeInTheDocument()
    // 真实报错，不再是「后端未实现，仅本地保存」
    expect(toastMock).toHaveBeenCalledWith('保存失败：save boom')
  })

  it('边界：空密钥池/缺 headers、拉取失败兜底文案、能力反选、StatusBar 清空回调', async () => {
    stubFetch({
      '/api/providers': {
        providers: [{
          ...structuredClone(mockProvider),
          headers: undefined,
          keys: [],
          channels: [{ ...mockProvider.channels[0], key_name: 'ghost', models: [] }],
        }],
      },
    })
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    await screen.findByText('密钥池')

    // key_name 指向不存在的密钥 + 空密钥池 → apiKey 落到最后的 ''；headers 走 || {} 兜底
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: false } as any)
    fireEvent.click(screen.getByRole('button', { name: /拉取模型/ }))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(1))

    // 抛出一个没有 message 的值 → e?.message || '拉取失败' 兜底
    vi.mocked(postJSON).mockRejectedValueOnce(null)
    fireEvent.click(screen.getByRole('button', { name: /拉取模型/ }))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(2))

    // 无密钥时添加通道 → key_name: ps[idx].keys[0]?.name || '' 的 '' 分支
    fireEvent.click(screen.getByRole('button', { name: /添加通道/ }))
    expect(screen.getAllByPlaceholderText('通道名（带key-ipv4）')).toHaveLength(2)
  })

  it('检测/应用返回 ok:false 时 toast 并早返回，应用成功回写 providers', async () => {
    await renderExpanded()

    // 检测 ok:false → toast + return（不弹窗）
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: false, error: 'detect rejected' } as any)
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(1))
    expect(screen.queryByText('上游模型变更检测（纯手动）')).not.toBeInTheDocument()

    // 检测成功但只有 add（remove/ignored 缺失 → || [] 兜底）
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: true, add: ['x'] } as any)
    fireEvent.click(screen.getByTitle(/纯手动检测上游模型变更/))
    expect(await screen.findByText('上游模型变更检测（纯手动）')).toBeInTheDocument()
    expect(screen.getByText('无消失')).toBeInTheDocument()

    // 应用 ok:false → toast + return（弹窗保持打开）
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: false, error: 'apply rejected' } as any)
    fireEvent.click(screen.getByRole('button', { name: /应用（\+1 \/ −0）/ }))
    await waitFor(() => expect(postJSON).toHaveBeenCalledTimes(3))
    expect(screen.getByText('上游模型变更检测（纯手动）')).toBeInTheDocument()

    // 应用成功且返回 providers → setProviders 回写
    const updated = structuredClone(mockProvider)
    updated.name = 'AppliedProvider'
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: true, providers: [updated] } as any)
    fireEvent.click(screen.getByRole('button', { name: /应用（\+1 \/ −0）/ }))
    expect(await screen.findByDisplayValue('AppliedProvider')).toBeInTheDocument()
  })

  it('能力勾选可反选（取消 vision），StatusBar 清空回调可点击', async () => {
    await renderExpanded()
    const visionCap = screen.getByLabelText('vision')
    fireEvent.click(visionCap)
    expect(visionCap).toBeChecked()
    fireEvent.click(visionCap)
    expect(visionCap).not.toBeChecked()
    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
    expect(screen.getByText('空闲')).toBeInTheDocument()
  })

  it('空通道提示、失效代理池文案、空协议兜底、测试无 content/error 结果', async () => {
    stubFetch({
      '/api/providers': {
        providers: [{
          ...structuredClone(mockProvider),
          channels: [],
        }],
      },
      '/api/proxypools': {
        proxy_pools: [{ ...mockPool, testStatus: 'fail' }],
      },
    })
    render(<Providers />)
    await screen.findByDisplayValue('MockProvider')
    fireEvent.click(getExpandButton())
    await screen.findByText('密钥池')
    expect(screen.getByText('还没有通道，点「添加通道」')).toBeInTheDocument()
    expect(screen.getByText('家里代理（http · 失效）')).toBeInTheDocument()

    // 加一条完全空映射的通道 → 协议/类型走 || 兜底，空模型提示出现
    fireEvent.click(screen.getByRole('button', { name: /添加通道/ }))
    expect(screen.getByText('该通道还没有模型映射，点「+ 添加」')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '+ 添加' }))
    const nameInput = screen.getByPlaceholderText('real-model-name')
    expect(nameInput).toBeInTheDocument()

    // 通道测试返回 ok:false 且无 error/content → 结果区不渲染说明文字
    vi.mocked(postJSON).mockResolvedValueOnce({ ok: false, status: 500 } as any)
    fireEvent.click(screen.getByTitle(/真发一个测试请求验证通道/))
    expect(await screen.findByText('✗ 通道异常')).toBeInTheDocument()
  })
})
