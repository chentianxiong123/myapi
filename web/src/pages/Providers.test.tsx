import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react'
import Providers from '@/pages/Providers'
import { postJSON } from '@/lib/api'

// Providers 的保存/拉取/检测都走 api.postJSON，直接 mock 整个 api 模块比 mock fetch 更稳
vi.mock('@/lib/api', () => ({ postJSON: vi.fn() }))

/** 按 URL 分发 mock fetch（页面挂载时只读这两个 GET） */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/providers': { providers: [mockProvider] },
    '/api/proxypools': { pools: [mockPool] },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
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

describe('Providers 页（供应商 / 密钥池 / 通道）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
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
    // 代理池来自 /api/proxypools 的真数据，不是示例池
    expect(screen.getByText('家里代理（http · 可用）')).toBeInTheDocument()
    expect(screen.queryByText('家里 Clash（http · 可用）')).not.toBeInTheDocument()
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
})
