import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Tokens from '@/pages/Tokens'
import Toast from '@/components/Toast'

// 测试夹具：这些 key 代表"后端返回的真数据"，不是前端伪造的
type Tok = { name: string; key: string }
const REAL_TOKENS: Tok[] = [
  { name: '老张', key: 'sk-real-dev-laozhang-0001' },
  { name: '小李', key: 'sk-real-dev-xiaoli-0002' },
]
const BACKEND_KEY = 'sk-backend-csprng-9f8e7d6c' // 新建时由 mock 后端生成
const EMPTY_TEXT = '还没有设备密钥——点右上「分享给好友」创建'
const mask = (key: string) => key.slice(0, 14) + '••••••'

function jsonRes(data: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    json: async () => data,
  }
}

/**
 * 按 URL + method 分发。写操作回写内存 token 列表，以便断言重新加载后的 UI。
 * 关键：POST 时 key 由这里的 mock 后端生成（现实里是服务端 CSPRNG），
 * 前端若自行塞 key 会在请求体断言处暴露。
 */
function stubFetch(opts: {
  initial?: Tok[]
  generatedKey?: string
  failGet?: boolean
  rejectAll?: boolean
  saveResponse?: { ok: boolean; error?: string }
  rejectSave?: boolean
  rejectDelete?: boolean
} = {}) {
  let tokens: Tok[] = [...(opts.initial ?? REAL_TOKENS)]
  let seq = 0
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    if (opts.rejectAll) throw new Error('backend down')
    const method = init?.method ?? 'GET'
    if (!String(input).startsWith('/api/tokens')) {
      return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
    }
    if (method === 'GET') {
      return opts.failGet
        ? jsonRes({ ok: false, error: 'auth down' }, { ok: false, status: 503, statusText: 'Service Unavailable' })
        : jsonRes({ ok: true, tokens: tokens.map(t => ({ name: t.name, key: t.key })) })
    }
    if (opts.rejectSave && (method === 'POST' || method === 'PUT')) throw new Error('save broke')
    if (opts.rejectDelete && method === 'DELETE') throw new Error('delete broke')
    const body = JSON.parse(String(init?.body ?? '{}'))
    const override = opts.saveResponse
    if (override && !override.ok) return jsonRes(override) // 后端拒绝：不落库、不刷新
    if (method === 'POST') {
      const key = opts.generatedKey ?? `sk-backend-generated-${++seq}`
      tokens = [...tokens, { name: body.name, key }]
      return jsonRes({ ...(override ?? {}), ok: true, key })
    }
    if (method === 'PUT') {
      tokens = tokens.map(t => (t.key === body.key ? { name: body.name, key: body.key } : t))
      return jsonRes({ ...(override ?? {}), ok: true })
    }
    if (method === 'DELETE') {
      tokens = tokens.filter(t => t.name !== body.name)
      return jsonRes({ ok: true })
    }
    return jsonRes({ ok: false, error: 'unknown method' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function stubClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
}

function rowOf(name: string): HTMLTableRowElement {
  return screen.getByText(name).closest('tr') as HTMLTableRowElement
}

// 密钥列的两个按钮：[0]=显示/隐藏，[1]=复制（图标按钮没有 title，按 DOM 顺序取）
function keyButtons(row: HTMLTableRowElement): NodeListOf<Element> {
  return row.querySelectorAll('td')[1].querySelectorAll('button')
}

function callWithMethod(fetchMock: ReturnType<typeof stubFetch>, method: string) {
  // 不带 init 的 fetch（loadTokens 的 GET）默认就是 GET
  return fetchMock.mock.calls.find(c =>
    String(c[0]).startsWith('/api/tokens') && (c[1]?.method ?? 'GET') === method)
}

describe('Tokens 页（密钥管理，彻底去假数据）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })
  afterEach(() => { vi.unstubAllGlobals() })

  it('GET 真数据：渲染设备名 + 脱敏密钥 + 主密钥配置说明，表格只有 3 列', async () => {
    const fetchMock = stubFetch()
    render(<Tokens />)

    expect(await screen.findByText('老张')).toBeInTheDocument()
    expect(screen.getByText('小李')).toBeInTheDocument()
    expect(screen.getByText(mask(REAL_TOKENS[0].key))).toBeInTheDocument()
    expect(screen.getByText(mask(REAL_TOKENS[1].key))).toBeInTheDocument()
    expect(screen.queryByText(REAL_TOKENS[0].key)).not.toBeInTheDocument() // 默认脱敏

    expect(screen.getByText('密钥管理')).toBeInTheDocument()
    expect(screen.getAllByRole('columnheader')).toHaveLength(3)
    expect(screen.getByText('设备名')).toBeInTheDocument()
    expect(screen.getByText('密钥')).toBeInTheDocument()
    expect(screen.getByText('2 个设备')).toBeInTheDocument()

    expect(screen.getByText('主密钥')).toBeInTheDocument()
    expect(screen.getByText(/auth\.api_keys/)).toBeInTheDocument()
    expect(screen.getByText(/不统计用量/)).toBeInTheDocument()
    expect(callWithMethod(fetchMock, 'GET')).toBeTruthy()
  })

  it('GET 返回 ok:false 时不造假数据，显示空态', async () => {
    stubFetch({ failGet: true })
    render(<Tokens />)

    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()
    expect(screen.getByText('0 个设备')).toBeInTheDocument()
    expect(screen.queryByText('老张')).not.toBeInTheDocument()
    expect(screen.queryByText('小李')).not.toBeInTheDocument()
    // 主密钥区只是静态配置说明，不来自接口也不含假密钥/假统计
    expect(screen.getByText('主密钥')).toBeInTheDocument()
    expect(screen.getByText(/auth\.api_keys/)).toBeInTheDocument()
    expect(screen.queryByText(/73,301|sk-myapi-master-abc123/)).not.toBeInTheDocument()
  })

  it('fetch 整体 reject 时保持空列表', async () => {
    stubFetch({ rejectAll: true })
    render(<Tokens />)

    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()
    expect(screen.getByText('0 个设备')).toBeInTheDocument()
    expect(screen.queryByText('老张')).not.toBeInTheDocument()
  })

  it('新建：POST 只传 {name}，不含 key；后端返回 key 后 toast 显示，前端不调用 Math.random', async () => {
    const randomSpy = vi.spyOn(Math, 'random').mockReturnValue(0.123456789)
    const fetchMock = stubFetch({ initial: [], generatedKey: BACKEND_KEY })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()
    expect(screen.queryByText(BACKEND_KEY)).not.toBeInTheDocument() // 后端还没返回，页面不应有 key

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(callWithMethod(fetchMock, 'POST')).toBeTruthy())
    const call = callWithMethod(fetchMock, 'POST')!
    const body = JSON.parse(String(call[1]?.body ?? ''))
    expect(body).toEqual({ name: '小王' })
    expect(body).not.toHaveProperty('key') // key 必须由后端生成

    // toast 展示后端返回的 key
    expect(await screen.findByText(`设备密钥已创建：${BACKEND_KEY}`)).toBeInTheDocument()
    // 列表里出现的 key 与后端返回值一致，不是前端拼出来的
    expect(await screen.findByText('小王')).toBeInTheDocument()
    const row = rowOf('小王')
    fireEvent.click(keyButtons(row)[0]) // 展开密钥
    expect(row).toHaveTextContent(BACKEND_KEY)
    expect(screen.queryByText(/0\.123456789|sk-myapi-friend-[a-z0-9]{8}/)).not.toBeInTheDocument()
    expect(randomSpy).not.toHaveBeenCalled() // 彻底没有 Math.random 造密钥
  })

  it('新建弹窗只有设备名一个输入框，没有 key 输入/「换」/额度/过期/模型/IP 控件', async () => {
    stubFetch({ initial: [] })
    render(<Tokens />)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    expect(screen.getByRole('heading', { name: '分享给好友' })).toBeInTheDocument()
    const boxes = screen.getAllByRole('textbox') as HTMLInputElement[]
    expect(boxes).toHaveLength(1) // 只有设备名，没有可填/只读的 key 输入框
    expect(boxes[0].readOnly).toBe(false)
    expect(screen.queryByRole('button', { name: '换' })).not.toBeInTheDocument()
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()
    expect(screen.queryByPlaceholderText('如 100')).not.toBeInTheDocument()
    expect(screen.queryByPlaceholderText('2026-12-31 或留空永不过期')).not.toBeInTheDocument()
    expect(screen.queryByPlaceholderText('如 deepseek-*,gpt-4o 或留空全部')).not.toBeInTheDocument()
    expect(screen.queryByPlaceholderText('192.168.31.*')).not.toBeInTheDocument()
    // 唯一提到"额度/过期"的地方是说明性文字，明确告知后端不提供这些字段
    expect(screen.getByText(/不提供额度\/过期\/用量等字段/)).toBeInTheDocument()
  })

  it('编辑设备名：PUT 传 {name,key}，密钥只读，弹窗标题为「编辑设备名」', async () => {
    const fetchMock = stubFetch()
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    expect(await screen.findByText('编辑设备名')).toBeInTheDocument()
    expect(screen.queryByText('编辑好友密钥')).not.toBeInTheDocument()

    const boxes = screen.getAllByRole('textbox') as HTMLInputElement[]
    expect(boxes).toHaveLength(2) // 设备名 + 只读密钥
    const keyInput = boxes.find(i => i.readOnly)!
    expect(keyInput.value).toBe(REAL_TOKENS[0].key)
    expect(screen.queryByRole('button', { name: '换' })).not.toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '老张三' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(callWithMethod(fetchMock, 'PUT')).toBeTruthy())
    const body = JSON.parse(String(callWithMethod(fetchMock, 'PUT')![1]?.body ?? ''))
    expect(body).toEqual({ name: '老张三', key: REAL_TOKENS[0].key })
    expect(await screen.findByText('老张三')).toBeInTheDocument()
    expect(await screen.findByText('设备密钥已更新')).toBeInTheDocument()
  })

  it('删除：确认后 DELETE 只传 {name}，列表刷新并提示已删除', async () => {
    const fetchMock = stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('删除')[0])
    await waitFor(() => expect(callWithMethod(fetchMock, 'DELETE')).toBeTruthy())
    expect(JSON.parse(String(callWithMethod(fetchMock, 'DELETE')![1]?.body ?? ''))).toEqual({ name: '老张' })
    await waitFor(() => expect(screen.queryByText('老张')).not.toBeInTheDocument())
    expect(await screen.findByText('已删除')).toBeInTheDocument()
  })

  it('删除时取消确认：不发起 DELETE，行保留', async () => {
    const fetchMock = stubFetch()
    vi.stubGlobal('confirm', vi.fn(() => false))
    render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(screen.getByText('老张')).toBeInTheDocument()
    expect(callWithMethod(fetchMock, 'DELETE')).toBeFalsy()
  })

  it('删除请求 reject：提示网络错误且不移除行', async () => {
    stubFetch({ rejectDelete: true })
    vi.stubGlobal('confirm', vi.fn(() => true))
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('删除')[0])
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
    expect(screen.getByText('老张')).toBeInTheDocument()
  })

  it('密钥显示/隐藏与复制：复制拿到完整 key 并 toast', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    stubClipboard(writeText)
    stubFetch()
    render(<><Tokens /><Toast /></>)
    const row = await screen.findByText('老张').then(() => rowOf('老张'))
    const buttons = keyButtons(row)

    expect(screen.queryByText(REAL_TOKENS[0].key)).not.toBeInTheDocument()
    fireEvent.click(buttons[0])
    expect(screen.getByText(REAL_TOKENS[0].key)).toBeInTheDocument()
    fireEvent.click(buttons[0])
    expect(screen.queryByText(REAL_TOKENS[0].key)).not.toBeInTheDocument()

    fireEvent.click(buttons[1])
    expect(writeText).toHaveBeenCalledWith(REAL_TOKENS[0].key)
    expect(await screen.findByText('密钥已复制')).toBeInTheDocument()
  })

  it('复制失败时提示复制失败', async () => {
    stubClipboard(vi.fn().mockRejectedValue(new Error('denied')))
    stubFetch()
    render(<><Tokens /><Toast /></>)
    const row = await screen.findByText('老张').then(() => rowOf('老张'))

    fireEvent.click(keyButtons(row)[1])
    expect(await screen.findByText('复制失败')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '清空日志' })).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
  })

  it('设备名为空：提示请填设备名且不发请求', async () => {
    const fetchMock = stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('请填设备名')).toBeInTheDocument()
    expect(screen.getByPlaceholderText('如 老张')).toBeInTheDocument()
    expect(callWithMethod(fetchMock, 'POST')).toBeFalsy()
  })

  it('保存返回 ok:false 带 error：展示后端错误，弹窗不关闭', async () => {
    stubFetch({ initial: [], saveResponse: { ok: false, error: 'quota full' } })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('quota full')).toBeInTheDocument()
    expect(screen.getByPlaceholderText('如 老张')).toBeInTheDocument()
  })

  it('保存返回 ok:false 无 error：展示兜底保存失败', async () => {
    stubFetch({ initial: [], saveResponse: { ok: false } })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('保存失败')).toBeInTheDocument()
  })

  it('保存请求 reject：提示网络错误', async () => {
    stubFetch({ initial: [], rejectSave: true })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(EMPTY_TEXT)).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
  })

  it('页面与表格都不存在假数据字段文案/假统计（73,301 / 100万 / 永不过期 / 状态启用 / friendReq）', async () => {
    stubFetch()
    const { container } = render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    expect(screen.queryByText(/73,301|100万|永不过期|状态启用|friendReq|总请求|不限量/)).not.toBeInTheDocument()
    expect(screen.queryByText(/额度（|过期时间|请求数|IP 限制|模型限制/)).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '换' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '停用' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '启用' })).not.toBeInTheDocument()
    expect(screen.queryByTitle('显示/隐藏')).not.toBeInTheDocument()
    expect(screen.queryByTitle('复制')).not.toBeInTheDocument()
    expect(container.querySelectorAll('th')).toHaveLength(3)
    // 表格里没有假的状态列/用量列
    expect(container.querySelectorAll('tbody tr')[0].querySelectorAll('td')).toHaveLength(3)
  })

  it('编辑弹窗可通过 ✕、取消、遮罩三种方式关闭', async () => {
    stubFetch()
    const { container } = render(<Tokens />)
    expect(await screen.findByText('老张')).toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    expect(await screen.findByText('编辑设备名')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '✕' }))
    expect(screen.queryByText('编辑设备名')).not.toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByText('编辑设备名')).not.toBeInTheDocument()

    fireEvent.click(screen.getAllByTitle('编辑')[0])
    fireEvent.click(container.querySelector('div.fixed.inset-0.z-50')!)
    expect(screen.queryByText('编辑设备名')).not.toBeInTheDocument()
  })

  it('后端行缺 name/key 时不崩：显示兜底脱敏占位，且编辑时提示密钥缺失', async () => {
    const fetchMock = stubFetch({ initial: [{ name: '', key: '' }] })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText('1 个设备')).toBeInTheDocument()
    expect(screen.getByText('••••••')).toBeInTheDocument()

    fireEvent.click(screen.getByTitle('编辑'))
    expect(await screen.findByText('编辑设备名')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '老王' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('密钥缺失，请删除后重建')).toBeInTheDocument()
    expect(callWithMethod(fetchMock, 'PUT')).toBeFalsy()
  })
})
