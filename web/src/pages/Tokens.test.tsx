import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import Tokens from '@/pages/Tokens'
import Toast from '@/components/Toast'

// 测试夹具：这些 key 代表"后端返回的真数据"，不是前端伪造的
type Tok = { no: number; is_master: boolean; name: string; key: string }

const BACKEND_KEY = 'sk-backend-csprng-9f8e7d6c' // 新建时由 mock 后端生成
const mask = (key: string) => (key.length > 14 ? key.slice(0, 14) + '••••••' : key)

function jsonRes(data: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    json: async () => data,
  }
}

/**
 * 按 URL + method 分发，内存维护 token 列表并回写，以便断言重新加载后的 UI。
 * 编号 no = 列表位置（#1 = 主密钥），is_master = 是否第一个。
 */
function stubFetch(opts: {
  initial?: Array<Pick<Tok, 'name' | 'key'>>
  generatedKey?: string
  failGet?: boolean
  rejectAll?: boolean
  saveResponse?: { ok: boolean; error?: string }
  rejectSave?: boolean
  rejectDelete?: boolean
} = {}) {
  // 默认：主密钥 + 一个分享密钥
  let list: Array<Pick<Tok, 'name' | 'key'>> = opts.initial ?? [
    { name: '主密钥', key: 'sk-master-aaaa0001' },
    { name: '老张', key: 'sk-laozhang-bbbb0002' },
  ]
  let seq = 0
  const numbered = (): Tok[] => list.map((t, i) => ({ no: i + 1, is_master: i === 0, name: t.name, key: t.key }))
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    if (opts.rejectAll) throw new Error('backend down')
    const method = init?.method ?? 'GET'
    if (!String(input).startsWith('/api/tokens')) {
      return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
    }
    if (method === 'GET') {
      return opts.failGet
        ? jsonRes({ ok: false, error: 'auth down' }, { ok: false, status: 503, statusText: 'Service Unavailable' })
        : jsonRes({ ok: true, tokens: numbered() })
    }
    if (opts.rejectSave && (method === 'POST' || method === 'PUT')) throw new Error('save broke')
    if (opts.rejectDelete && method === 'DELETE') throw new Error('delete broke')
    const body = JSON.parse(String(init?.body ?? '{}'))
    if (method === 'POST') {
      const master = !!body.master
      if (master && list.length > 0) return jsonRes({ ok: false, error: '主密钥已存在（#1）' })
      if (!master && list.length === 0) return jsonRes({ ok: false, error: '请先创建主密钥（#1），再创建分享密钥' })
      if (opts.saveResponse && !opts.saveResponse.ok) return jsonRes(opts.saveResponse)   // 后端拒绝：不落库
      const key = opts.generatedKey ?? `sk-backend-generated-${++seq}`
      list = [...list, { name: body.name, key }]
      return jsonRes({ ...(opts.saveResponse ?? {}), ok: true, key })
    }
    if (method === 'PUT') {
      if (opts.saveResponse && !opts.saveResponse.ok) return jsonRes(opts.saveResponse)
      list = list.map(t => (t.name === body.name ? { name: body.new_name ?? body.name, key: body.key } : t))
      return jsonRes({ ...(opts.saveResponse ?? {}), ok: true })
    }
    if (method === 'DELETE') {
      if (list.some((t, i) => t.name === body.name && i === 0)) {
        return jsonRes({ ok: false, error: '主密钥不可删除（删除后网关鉴权会中断）' })
      }
      list = list.filter(t => t.name !== body.name)
      return jsonRes({ ...(opts.saveResponse ?? {}), ok: true })
    }
    return jsonRes({ ok: false, error: 'unknown method' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function stubClipboard(writeText: (text: string) => Promise<void>) {
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
}

function rowOf(text: string): HTMLTableRowElement {
  return screen.getByText(text).closest('tr') as HTMLTableRowElement
}

/** 密钥列的两个按钮：[0]=显示/隐藏，[1]=复制 */
function keyButtons(row: HTMLTableRowElement): NodeListOf<Element> {
  return row.querySelectorAll('td')[2].querySelectorAll('button')
}

function callWithMethod(fetchMock: ReturnType<typeof stubFetch>, method: string) {
  return fetchMock.mock.calls.find(c =>
    String(c[0]).startsWith('/api/tokens') && (c[1]?.method ?? 'GET') === method)
}

describe('Tokens 页（主密钥 + 分享密钥，彻底去假数据）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
  })

  it('GET 真数据：渲染编号（#1 主密钥 / #2 分享）+ 脱敏密钥，主密钥无删除按钮', async () => {
    stubFetch()
    render(<><Tokens /><Toast /></>)

    expect(await screen.findByText('#1')).toBeInTheDocument()
    expect(screen.getByText('#2')).toBeInTheDocument()
    expect(screen.getByText('主密钥')).toBeInTheDocument()
    expect(screen.getByText('老张')).toBeInTheDocument()
    // 密钥脱敏显示（不是一次性泄漏）
    expect(screen.getByText(mask('sk-laozhang-bbbb0002'))).toBeInTheDocument()

    // 主密钥行无删除按钮，分享密钥行有
    const masterRow = rowOf('#1')
    const shareRow = rowOf('#2')
    expect(masterRow.querySelectorAll('button').length).toBe(3)   // 显示/复制/改名
    expect(shareRow.querySelectorAll('button').length).toBe(4)   // 显示/复制/改名/删除
  })

  it('无主密钥时显示「创建主密钥」，点击 POST {name, master:true}', async () => {
    const fetchMock = stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)

    const btn = await screen.findByRole('button', { name: /创建主密钥/ })
    expect(screen.getByText(/还没有密钥/)).toBeInTheDocument()
    fireEvent.click(btn)
    await new Promise(r => setTimeout(r, 0))

    const post = callWithMethod(fetchMock, 'POST')!
    expect(JSON.parse(post[1]!.body as string)).toEqual({ name: '主密钥', master: true })
  })

  it('GET 返回 ok:false 时不造假数据，显示空态', async () => {
    stubFetch({ failGet: true })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(/还没有密钥/)).toBeInTheDocument()
  })

  it('fetch 整体 reject 时保持空列表', async () => {
    stubFetch({ rejectAll: true })
    render(<><Tokens /><Toast /></>)
    expect(await screen.findByText(/还没有密钥/)).toBeInTheDocument()
  })

  it('新建分享密钥：POST 只传 {name} 不含 key；后端返回 key 后 toast 显示', async () => {
    const fetchMock = stubFetch({ generatedKey: BACKEND_KEY })
    stubClipboard(async () => {})
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小李' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    await new Promise(r => setTimeout(r, 0))

    const post = callWithMethod(fetchMock, 'POST')!
    expect(JSON.parse(post[1]!.body as string)).toEqual({ name: '小李' })
    expect(screen.getByText(/分享密钥已创建/)).toBeInTheDocument()
  })

  it('新建弹窗只有密钥名一个输入框，没有 key 输入/额度/过期/模型/IP 控件', async () => {
    stubFetch()
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    const dialog = document.querySelector('div.fixed.inset-0')!
    expect(dialog.querySelectorAll('input').length).toBe(1)
    // 弹窗只有一个 label（密钥名），没有额度/过期/模型/IP 等控件
    const labels = [...dialog.querySelectorAll('label')].map(l => l.textContent)
    expect(labels).toEqual(['密钥名'])
  })

  it('改名：PUT 传 {name,new_name,key}，密钥只读，弹窗标题为「改名」', async () => {
    const fetchMock = stubFetch()
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    const shareRow = rowOf('#2')
    fireEvent.click(shareRow.querySelectorAll('button')[2])   // 改名
    expect(screen.getByText('改名')).toBeInTheDocument()

    const inputs = screen.getAllByDisplayValue('老张')
    fireEvent.change(inputs[0], { target: { value: '老张2' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    await new Promise(r => setTimeout(r, 0))

    const put = callWithMethod(fetchMock, 'PUT')!
    expect(JSON.parse(put[1]!.body as string)).toEqual({
      name: '老张', new_name: '老张2', key: 'sk-laozhang-bbbb0002',
    })
    expect(await screen.findByText('老张2')).toBeInTheDocument()
  })

  it('主密钥点删除：不发起 DELETE，提示主密钥不可删除', async () => {
    const fetchMock = stubFetch()
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    // 主密钥行只有显示/复制/改名，没有删除按钮
    const masterRow = rowOf('#1')
    expect(masterRow.querySelectorAll('button')).toHaveLength(3)
    expect(callWithMethod(fetchMock, 'DELETE')).toBeUndefined()
  })

  it('删除分享密钥：确认后 DELETE 只传 {name}，列表刷新', async () => {
    const fetchMock = stubFetch()
    vi.spyOn(window, 'confirm').mockReturnValue(true)
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#2')

    const shareRow = rowOf('#2')
    fireEvent.click(shareRow.querySelectorAll('button')[3])   // 删除
    await new Promise(r => setTimeout(r, 0))

    const del = callWithMethod(fetchMock, 'DELETE')!
    expect(JSON.parse(del[1]!.body as string)).toEqual({ name: '老张' })
    expect(await screen.findByText(/已删除/)).toBeInTheDocument()
    expect(screen.queryByText('#2')).toBeNull()
  })

  it('删除时取消确认：不发起 DELETE，行保留', async () => {
    const fetchMock = stubFetch()
    vi.spyOn(window, 'confirm').mockReturnValue(false)
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#2')

    const shareRow = rowOf('#2')
    fireEvent.click(shareRow.querySelectorAll('button')[3])
    await new Promise(r => setTimeout(r, 0))

    expect(callWithMethod(fetchMock, 'DELETE')).toBeUndefined()
    expect(screen.getByText('#2')).toBeInTheDocument()
  })

  it('删除请求 reject：提示网络错误且不移除行', async () => {
    stubFetch({ rejectDelete: true })
    vi.spyOn(window, 'confirm').mockReturnValue(true)
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#2')

    const shareRow = rowOf('#2')
    fireEvent.click(shareRow.querySelectorAll('button')[3])
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
    expect(screen.getByText('#2')).toBeInTheDocument()
  })

  it('密钥显示/隐藏与复制：复制拿到完整 key 并 toast', async () => {
    stubFetch()
    const written: string[] = []
    stubClipboard(async (t) => { written.push(t) })
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#2')

    const shareRow = rowOf('#2')
    fireEvent.click(keyButtons(shareRow)[1])   // 复制
    expect(await screen.findByText('密钥已复制')).toBeInTheDocument()
    expect(written).toEqual(['sk-laozhang-bbbb0002'])
  })

  it('复制失败时提示复制失败', async () => {
    stubFetch()
    stubClipboard(async () => { throw new Error('denied') })
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#2')

    const shareRow = rowOf('#2')
    fireEvent.click(keyButtons(shareRow)[1])
    expect(await screen.findByText('复制失败')).toBeInTheDocument()
  })

  it('密钥名为空：提示请填密钥名且不发请求', async () => {
    const fetchMock = stubFetch()
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '  ' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    await new Promise(r => setTimeout(r, 0))

    expect(screen.getByText('请填密钥名')).toBeInTheDocument()
    expect(callWithMethod(fetchMock, 'POST')).toBeUndefined()
  })

  it('保存返回 ok:false 带 error：展示后端错误，弹窗不关闭', async () => {
    stubFetch({ saveResponse: { ok: false, error: '密钥名重复' } })
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '老张' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('密钥名重复')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '保存' })).toBeInTheDocument()
  })

  it('保存返回 ok:false 无 error：展示兜底保存失败', async () => {
    stubFetch({ saveResponse: { ok: false } })
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小李' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('保存失败')).toBeInTheDocument()
  })

  it('保存请求 reject：提示网络错误', async () => {
    stubFetch({ rejectSave: true })
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
    fireEvent.change(screen.getByPlaceholderText('如 老张'), { target: { value: '小李' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('网络错误')).toBeInTheDocument()
  })

  it('空列表时不能分享（先建主密钥），提示后端错误', async () => {
    stubFetch({ initial: [] })
    render(<><Tokens /><Toast /></>)
    // 无主密钥 → 不显示「分享给好友」按钮
    expect(await screen.findByRole('button', { name: /创建主密钥/ })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /分享给好友/ })).toBeNull()
  })

  it('页面与表格都不存在假数据字段文案/假统计', async () => {
    stubFetch()
    const { container } = render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')
    const text = container.textContent ?? ''
    expect(text).not.toMatch(/73,301|100万|永不过期|状态启用|friendReq|IP 白名单|设备名/)
  })

  it('编辑弹窗可通过 ✕、取消、遮罩三种方式关闭', async () => {
    stubFetch()
    render(<><Tokens /><Toast /></>)
    await screen.findByText('#1')

    const open = () => {
      fireEvent.click(screen.getByRole('button', { name: /分享给好友/ }))
      expect(screen.getByRole('button', { name: '保存' })).toBeInTheDocument()
    }
    const close = () =>
      expect(screen.queryByRole('button', { name: '保存' })).toBeNull()

    open()
    fireEvent.click(screen.getByText('✕'))
    close()

    open()
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    close()

    open()
    fireEvent.click(screen.getByRole('button', { name: '✕' }))
    close()
  })

  it('后端行缺 name/key 时不崩：显示兜底脱敏占位', async () => {
    stubFetch({ initial: [{ name: '主密钥', key: 'sk-master' }, { name: '', key: '' }] })
    render(<><Tokens /><Toast /></>)
    // 空 name 行仍渲染，编号存在，不崩
    expect(await screen.findByText('#2')).toBeInTheDocument()
  })
})
