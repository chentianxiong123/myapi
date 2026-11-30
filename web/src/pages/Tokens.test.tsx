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
function stubFetch(opts: { initial?: Tok[]; failGet?: boolean; rejectAll?: boolean } = {}) {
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
      const body = JSON.parse(String(init?.body ?? '{}'))
      if (method === 'POST') tokens = [...tokens, { name: body.name, key: body.key }]
      if (method === 'PUT') tokens = tokens.map(t => t.key === body.key ? { name: body.name, key: body.key } : t)
      if (method === 'DELETE') tokens = tokens.filter(t => t.name !== body.name)
      return jsonRes({ ok: true })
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
    expect(JSON.parse(call[1].body).name).toBe('小王')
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
})
