import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Tokens from '@/pages/Tokens'
import Toast from '@/components/Toast'

type Tok = { name: string; key: string }

const REAL_TOKENS: Tok[] = [
  { name: '老张', key: 'sk-myapi-friend-xxx111' },
  { name: '小李', key: 'sk-myapi-friend-yyy222' },
]

function jsonRes(data: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    json: async () => data,
  }
}

/** 按 URL + method 分发；写操作回写内存 token 列表，便于断言重新加载后的 UI */
function stubFetch(opts: {
  initial?: Tok[]
  failGet?: boolean
  rejectAll?: boolean
  saveResponse?: { ok: boolean; error?: string }
  rejectSave?: boolean
  rejectDelete?: boolean
} = {}) {
  let tokens: Tok[] = [...(opts.initial ?? REAL_TOKENS)]
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    if (opts.rejectAll) throw new Error('backend down')
    const url = String(input)
    const method = init?.method ?? 'GET'
    if (url.startsWith('/api/tokens')) {
      if (method === 'GET') {
        return opts.failGet
          ? jsonRes({ ok: false, error: 'auth down' }, { ok: false, status: 503, statusText: 'Service Unavailable' })
          : jsonRes({ ok: true, tokens: tokens.map(t => ({ name: t.name, key: t.key })) })
      }
      if (opts.rejectSave && (method === 'POST' || method === 'PUT')) throw new Error('save broke')
      if (opts.rejectDelete && method === 'DELETE') throw new Error('delete broke')
      const body = JSON.parse(String(init?.body ?? '{}'))
      if (method === 'POST') tokens = [...tokens, { name: body.name, key: body.key }]
      if (method === 'PUT') tokens = tokens.map(t => t.key === body.key ? { name: body.name, key: body.key } : t)
      if (method === 'DELETE') tokens = tokens.filter(t => t.name !== body.name)
      return jsonRes(opts.saveResponse ?? { ok: true })
    }
    return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

describe('Tokens 页（密钥管理）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })
  afterEach(() => { vi.unstubAllGlobals() })

  it('渲染 /api/tokens 真数据（好友列表 + 主密钥统计）', async () => {
    const fetchMock = stubFetch()
    render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()
    expect(screen.getByText('小李')).toBeInTheDocument()
    expect(screen.getByText('密钥管理')).toBeInTheDocument()
    expect(screen.getByText('我的主密钥')).toBeInTheDocument()
    expect(screen.getByText(/73,301/)).toBeInTheDocument()
    expect(screen.getByText(/2 好友 · 2 启用 · 0 请求/)).toBeInTheDocument()
    expect(fetchMock.mock.calls.some((c: any[]) => String(c[0]).startsWith('/api/tokens'))).toBe(true)
  })

  it('API 失败时不造假数据，显示好友空态', async () => {
    stubFetch({ failGet: true })
    render(<Tokens />)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    expect(screen.queryByText('老张')).not.toBeInTheDocument()
    expect(screen.queryByText('小李')).not.toBeInTheDocument()
    // 主密钥卡片是页面固有内容，不来自接口，仍正常展示
    expect(screen.getByText('我的主密钥')).toBeInTheDocument()
  })

  it('fetch 整体 reject 时也保持空列表', async () => {
    stubFetch({ rejectAll: true })
    render(<Tokens />)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    expect(screen.queryByText('老张')).not.toBeInTheDocument()
  })

  it('分享给好友：填名保存走 POST /api/tokens 并刷新列表', async () => {
    const fetchMock = stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    expect(screen.getByText('好友名')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/tokens') && c[1]?.method === 'POST')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/tokens') && c[1]?.method === 'POST')!
    expect(JSON.parse(String(call[1]?.body ?? '')).name).toBe('小王')
    expect(await screen.findByText('小王')).toBeInTheDocument()
    expect(await screen.findByText('设备密钥已创建')).toBeInTheDocument()
  })

  it('编辑好友：保存走 PUT /api/tokens 并更新列表', async () => {
    const fetchMock = stubFetch()
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    expect(await screen.findByText('编辑好友密钥')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '老张三' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/tokens') && c[1]?.method === 'PUT')).toBe(true)
    })
    expect(await screen.findByText('老张三')).toBeInTheDocument()
    expect(await screen.findByText('设备密钥已更新')).toBeInTheDocument()
  })

  it('删除好友：确认后走 DELETE /api/tokens 并移除行', async () => {
    const fetchMock = stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('删除')[0])
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/tokens') && c[1]?.method === 'DELETE'
        && JSON.parse(c[1].body).name === '老张')).toBe(true)
    })
    await waitFor(() => expect(screen.queryByText('老张')).not.toBeInTheDocument())
    expect(await screen.findByText('已删除')).toBeInTheDocument()
  })

  it('主密钥停用/启用切换 + 复制密钥', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()

    expect(screen.getByRole('button', { name: '停用' })).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '停用' }))
    expect(screen.getByRole('button', { name: '启用' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '停用' })).not.toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('复制')[0])
    expect(writeText).toHaveBeenCalledWith('sk-myapi-master-abc123')
    expect(await screen.findByText('密钥已复制')).toBeInTheDocument()
  })

  it('后端行缺 name/key：使用兜底 id，并能进入编辑弹窗', async () => {
    stubFetch({ initial: [{ name: '', key: '' }] })
    render(<Tokens />)
    expect(await screen.findByText('1 好友 · 1 启用 · 0 请求')).toBeInTheDocument()
    expect(screen.getByText('••••••')).toBeInTheDocument()

    fireEvent.click(screen.getByTitle('编辑'))
    expect(await screen.findByText('编辑好友密钥')).toBeInTheDocument()
  })

  it('主密钥切回启用、显示/隐藏完整密钥、复制失败、清空日志按钮', async () => {
    const writeText = vi.fn().mockRejectedValue(new Error('denied'))
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '停用' }))
    expect(await screen.findByText('主密钥已停用')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '启用' }))
    expect(await screen.findByText('主密钥已启用')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '停用' })).toBeInTheDocument()

    fireEvent.click(screen.getByTitle('显示/隐藏'))
    expect(screen.getByText('sk-myapi-master-abc123')).toBeInTheDocument()
    fireEvent.click(screen.getByTitle('显示/隐藏'))
    expect(screen.queryByText('sk-myapi-master-abc123')).not.toBeInTheDocument()
    expect(screen.getByText('sk-myapi-maste••••••••••')).toBeInTheDocument()

    fireEvent.click(screen.getByTitle('复制'))
    expect(await screen.findByText('复制失败')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '清空日志' })).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
  })

  it('好友密钥显示/隐藏与复制、状态切换双向', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
    stubFetch()
    render(<><Tokens /><Toast /></>)
    const row = await screen.findByText('老张').then(el => el.closest('tr')!)
    const keyButtons = row.querySelectorAll('td')[1].querySelectorAll('button')

    expect(screen.queryByText('sk-myapi-friend-xxx111')).not.toBeInTheDocument()
    fireEvent.click(keyButtons[0])
    expect(screen.getByText('sk-myapi-friend-xxx111')).toBeInTheDocument()
    fireEvent.click(keyButtons[0])
    expect(screen.queryByText('sk-myapi-friend-xxx111')).not.toBeInTheDocument()

    fireEvent.click(keyButtons[1])
    expect(writeText).toHaveBeenCalledWith('sk-myapi-friend-xxx111')
    expect(await screen.findByText('密钥已复制')).toBeInTheDocument()

    const statusBtn = row.querySelector('button[title="禁用"]')!
    fireEvent.click(statusBtn)
    expect(await screen.findByTitle('启用')).toBeInTheDocument()
    expect(row).toHaveTextContent('禁用')
    fireEvent.click(row.querySelector('button[title="启用"]')!)
    expect(row.querySelector('button[title="禁用"]')).not.toBeNull()
    expect(row).toHaveTextContent('启用')
  })

  it('删除密钥时取消确认：不发起 DELETE，行保留', async () => {
    const fetchMock = stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()
    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(screen.getByText('老张')).toBeInTheDocument()
    expect(fetchMock.mock.calls.some((c: any[]) => c[1]?.method === 'DELETE')).toBe(false)
  })

  it('删除请求失败：提示网络错误且不移除行', async () => {
    stubFetch({ rejectDelete: true })
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()
    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
    expect(screen.getByText('老张')).toBeInTheDocument()
  })

  it('保存时好友名为空：提示填写设备名且不发请求', async () => {
    const fetchMock = stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('请填设备名')).toBeInTheDocument()
    expect(screen.getByText('好友名')).toBeInTheDocument()
    expect(fetchMock.mock.calls.some((c: any[]) => c[1]?.method === 'POST')).toBe(false)
  })

  it('保存返回 ok:false 带 error：展示后端错误且弹窗不关闭', async () => {
    stubFetch({ initial: [], saveResponse: { ok: false, error: 'quota full' } })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('quota full')).toBeInTheDocument()
    expect(screen.getByText('好友名')).toBeInTheDocument()
  })

  it('保存返回 ok:false 无 error：展示兜底保存失败', async () => {
    stubFetch({ initial: [], saveResponse: { ok: false } })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('保存失败')).toBeInTheDocument()
  })

  it('保存请求 reject：提示网络错误', async () => {
    stubFetch({ initial: [], rejectSave: true })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('还没有好友密钥——点右上「分享给好友」创建')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
  })

  it('编辑弹窗各字段可编辑：换密钥/额度/过期/不限/模型/IP', async () => {
    stubFetch()
    render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()
    fireEvent.click(screen.getAllByTitle('编辑')[0])
    expect(await screen.findByText('编辑好友密钥')).toBeInTheDocument()

    const readonlyInput = () => screen.getAllByRole('textbox')
      .find(i => (i as HTMLInputElement).readOnly) as HTMLInputElement
    const oldKey = readonlyInput().value
    fireEvent.click(screen.getByRole('button', { name: '换' }))
    expect(readonlyInput().value).not.toBe(oldKey)

    const quota = screen.getByPlaceholderText('如 100') as HTMLInputElement
    fireEvent.change(quota, { target: { value: '80' } })
    expect((screen.getByPlaceholderText('如 100') as HTMLInputElement).value).toBe('80')
    fireEvent.change(screen.getByPlaceholderText('如 100'), { target: { value: '' } })
    expect((screen.getByPlaceholderText('如 100') as HTMLInputElement).value).toBe('0')

    fireEvent.change(screen.getByPlaceholderText('2026-12-31 或留空永不过期'), { target: { value: '2027-01-01' } })
    expect(screen.getByPlaceholderText('2026-12-31 或留空永不过期')).toHaveValue('2027-01-01')

    const unlimited = screen.getByRole('checkbox') as HTMLInputElement
    fireEvent.click(unlimited)
    expect((screen.getByPlaceholderText('如 100') as HTMLInputElement).value).toBe('')
    fireEvent.click(unlimited)
    expect((screen.getByPlaceholderText('如 100') as HTMLInputElement).value).toBe('0')

    fireEvent.change(screen.getByPlaceholderText('如 deepseek-*,gpt-4o 或留空全部'), { target: { value: 'deepseek-*, gpt-4o' } })
    expect(screen.getByPlaceholderText('如 deepseek-*,gpt-4o 或留空全部')).toHaveValue('deepseek-*, gpt-4o')
    fireEvent.change(screen.getByPlaceholderText('192.168.31.*'), { target: { value: '10.0.0.*' } })
    expect(screen.getByPlaceholderText('192.168.31.*')).toHaveValue('10.0.0.*')
  })

  it('编辑弹窗可通过 ✕、取消、遮罩三种方式关闭', async () => {
    stubFetch()
    const { container } = render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    expect(await screen.findByText('编辑好友密钥')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '✕' }))
    expect(screen.queryByText('编辑好友密钥')).not.toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByText('编辑好友密钥')).not.toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    fireEvent.click(container.querySelector('div.fixed.inset-0.z-50')!)
    expect(screen.queryByText('编辑好友密钥')).not.toBeInTheDocument()
  })
})
