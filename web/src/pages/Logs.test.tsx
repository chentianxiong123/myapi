import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Logs from '@/pages/Logs'

/** /api/logs 返回行：字段按 Logs.tsx 的 adaptLog 实际读取 */
const rows = [
  {
    id: 'l1', ts: '2026-11-29T16:00:00Z', model: 'deepseek-chat', request_model: 'auto',
    provider: 'deepseek', app_type: 'pi', downstream_key: '主密钥', session_id: 'sess-1',
    input_tokens: 100, output_tokens: 50, cache_read_tokens: 200, cache_creation_tokens: 10,
    latency_ms: 1200, ttft_ms: 120, status: 200, error: null,
  },
  {
    id: 'l2', ts: '2026-11-29T16:01:00Z', model: 'agnes-chat', request_model: 'flash',
    provider: 'agnes', app_type: 'codex', downstream_key: '好友A', session_id: '',
    input_tokens: 80, output_tokens: 20, cache_read_tokens: 40, cache_creation_tokens: 0,
    latency_ms: 500, ttft_ms: 90, status: 500, error: 'upstream 500',
  },
]

/** 按 URL 分发 mock fetch：Logs 只打 /api/logs?limit=N */
function stubFetch(payload: unknown = { logs: rows }) {
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = String(input)
    if (url.startsWith('/api/logs')) return { ok: true, json: async () => payload }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('Logs 页（通用日志）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    localStorage.clear()   // 列勾选/条数等持久化配置：每个用例从零开始
  })

  it('按 URL 分发真数据：表头/模型/应用/token 数全部渲染', async () => {
    stubFetch()
    render(<Logs />)

    expect(await screen.findByRole('button', { name: '请求日志' })).toBeInTheDocument()
    expect(screen.getByText('显示 2 / 2 条')).toBeInTheDocument()
    expect(screen.getByText('deepseek-chat')).toBeInTheDocument()
    expect(screen.getByText('agnes-chat')).toBeInTheDocument()
    expect(screen.getByText('deepseek')).toBeInTheDocument()        // provider 用后端真值
    expect(screen.queryByText('#8')).not.toBeInTheDocument()       // 不再编造 provider 编号
    expect(screen.getAllByText('总').length).toBeGreaterThanOrEqual(2)   // 用量列「总输入」标签
    expect(screen.getAllByText('输出').length).toBeGreaterThanOrEqual(2) // 用量列「输出」标签
    expect(screen.getAllByText('100').length).toBeGreaterThan(0)   // 行1 总输入 = 后端 input_tokens（含缓存）
    expect(screen.getAllByText('200').length).toBeGreaterThan(0)   // 行1 缓存↓
    expect(screen.getAllByText('20').length).toBeGreaterThan(0)    // 行2 输出
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/logs?limit=100'))).toBe(true)
  })

  it('API 非 ok：显示“日志加载失败”+ 空表，不造假数据', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({
      ok: false, status: 502, statusText: 'Bad Gateway', json: async () => ({}),
    })))
    render(<Logs />)

    expect(await screen.findByText('日志加载失败')).toBeInTheDocument()
    expect(screen.getByText('502 Bad Gateway')).toBeInTheDocument()
    expect(screen.getByText('没有日志')).toBeInTheDocument()
    expect(screen.getByText('显示 0 / 0 条')).toBeInTheDocument()
    expect(screen.queryByText('deepseek-chat')).not.toBeInTheDocument()
  })

  it('后端 error 字段 / fetch reject：展示真实错误且不塞假日志', async () => {
    stubFetch({ error: { message: 'db locked' }, logs: [] })
    render(<Logs />)
    expect(await screen.findByText('日志加载失败')).toBeInTheDocument()
    expect(screen.getByText('db locked')).toBeInTheDocument()
    expect(screen.getByText('没有日志')).toBeInTheDocument()
  })

  it('模型名称筛选：仅保留命中行，清空后恢复', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    const input = screen.getByPlaceholderText('模型名称...')
    fireEvent.change(input, { target: { value: 'deepseek' } })
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.queryByText('agnes-chat')).not.toBeInTheDocument()

    fireEvent.change(input, { target: { value: '' } })
    expect(screen.getByText('显示 2 / 2 条')).toBeInTheDocument()
  })

  it('成功/错误类型下拉筛选：错误只留 error 行', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    // 第一个 combobox = 类型筛选（all/success/error）
    fireEvent.change(screen.getAllByRole('combobox')[0], { target: { value: 'error' } })
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.queryByText('deepseek-chat')).not.toBeInTheDocument()
    expect(screen.getByText('agnes-chat')).toBeInTheDocument()
  })

  it('状态码下拉：选 500 后只显示该状态码的行', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.click(screen.getByRole('button', { name: /全部状态码/ }))
    fireEvent.click(screen.getByRole('button', { name: '500' }))
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.queryByText('deepseek-chat')).not.toBeInTheDocument()
    expect(screen.getByText('agnes-chat')).toBeInTheDocument()
  })

  it('分页：60 条分两页，点第 2 页显示后续行', async () => {
    const many = Array.from({ length: 60 }, (_, i) => ({
      id: `l${i}`, ts: '2026-11-29T16:00:00Z', model: `mock-model-${i}`,
      provider: 'deepseek', app_type: 'pi', downstream_key: '主密钥', session_id: '',
      input_tokens: 10, output_tokens: 5, cache_read_tokens: 2, cache_creation_tokens: 0,
      latency_ms: 100, ttft_ms: 50, status: 200, error: null,
    }))
    stubFetch({ logs: many })
    render(<Logs />)

    expect(await screen.findByText('显示 60 / 60 条')).toBeInTheDocument()
    expect(screen.getByText('共 60 条')).toBeInTheDocument()
    expect(screen.queryByText('mock-model-55')).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '2' }))
    expect(await screen.findByText('mock-model-55')).toBeInTheDocument()
    expect(screen.queryByText('mock-model-0')).not.toBeInTheDocument()
  })

  it('刷新按钮重新按 URL 请求日志', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    const before = (globalThis.fetch as any).mock.calls.length
    fireEvent.click(screen.getByRole('button', { name: /刷新/ }))
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.length).toBeGreaterThan(before)
    })
    const logsUrls = (globalThis.fetch as any).mock.calls
      .map((c: any[]) => String(c[0])).filter((u: string) => u.startsWith('/api/logs'))
    expect(logsUrls.length).toBeGreaterThanOrEqual(2)
  })

  it('列选择器：打开“状态码”列后表格出现状态码', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')
    expect(screen.queryByText('状态码')).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /^列 / }))
    fireEvent.click(screen.getByRole('button', { name: '状态码' }))
    // 菜单仍打开，所以「状态码」同时出现在菜单项和表头；精确断言表头已出现
    expect(screen.getAllByRole('columnheader').some(th => th.textContent === '状态码')).toBe(true)
    expect(screen.getAllByText('200').length).toBeGreaterThan(0)
  })

  it('渠道筛选 + 成功类型筛选：仅保留命中行', async () => {
    stubFetch()
    const { container } = render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.change(screen.getByPlaceholderText('渠道...'), { target: { value: 'agnes' } })
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.queryByText('deepseek-chat')).not.toBeInTheDocument()
    expect(screen.getByText('agnes-chat')).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('渠道...'), { target: { value: '' } })
    fireEvent.change(container.querySelectorAll('select')[0], { target: { value: 'success' } })
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.getByText('deepseek-chat')).toBeInTheDocument()
    expect(screen.queryByText('agnes-chat')).not.toBeInTheDocument()
  })

  it('导出按钮：按当前筛选结果生成 CSV 并释放 blob URL', async () => {
    stubFetch()
    const create = vi.fn(() => 'blob:logs-mock')
    const revoke = vi.fn()
    Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: create })
    Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: revoke })
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.change(screen.getByPlaceholderText('模型名称...'), { target: { value: 'agnes' } })
    fireEvent.click(screen.getByRole('button', { name: /导出/ }))
    expect(create).toHaveBeenCalledTimes(1)
    expect((create.mock.calls[0] as any[])[0]).toBeInstanceOf(Blob)
    expect(revoke).toHaveBeenCalledWith('blob:logs-mock')
    expect(click).toHaveBeenCalledTimes(1)
  })

  it('状态码菜单：开合切换、遮罩关闭、重置全部、选中项勾选', async () => {
    stubFetch()
    const { container } = render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.click(screen.getByRole('button', { name: /全部状态码/ }))
    expect(screen.getByRole('button', { name: '500' })).toBeInTheDocument()
    fireEvent.click(screen.getAllByRole('button', { name: /全部状态码/ })[0])
    expect(screen.queryByRole('button', { name: '500' })).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /全部状态码/ }))
    fireEvent.click(screen.getByRole('button', { name: '500' }))
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()

    // 选中 500 后再次打开：500 项带勾选图标，"全部状态码"项为占位 span
    fireEvent.click(screen.getByRole('button', { name: '500' }))
    const menuButtons = () => [...container.querySelectorAll('button')]
      .filter(b => b.className.includes('w-full'))
    const option500 = menuButtons().find(b => b.textContent?.trim() === '500')!
    expect(option500.querySelector('svg')).not.toBeNull()
    expect(menuButtons().find(b => b.textContent?.trim() === '全部状态码')!.querySelector('svg')).toBeNull()

    fireEvent.click(container.querySelector('div.fixed.inset-0.z-40')!)
    expect(menuButtons().length).toBe(0)

    fireEvent.click(screen.getByRole('button', { name: '500' }))
    fireEvent.click(menuButtons().find(b => b.textContent?.trim() === '全部状态码')!)
    expect(screen.getByText('显示 2 / 2 条')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /全部状态码/ })).toBeInTheDocument()
  })

  it('列菜单：遮罩关闭、列来回切换、开启默认隐藏列', async () => {
    stubFetch()
    const { container } = render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.click(screen.getByRole('button', { name: /^列 / }))
    fireEvent.click(container.querySelector('div.fixed.inset-0.z-40')!)
    expect(screen.queryByRole('button', { name: '状态码' })).not.toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /^列 / }))
    fireEvent.click(screen.getByRole('button', { name: '状态码' }))
    expect(screen.getAllByRole('columnheader').some(th => th.textContent === '状态码')).toBe(true)
    fireEvent.click(screen.getByRole('button', { name: '状态码' }))
    expect(screen.getAllByRole('columnheader').some(th => th.textContent === '状态码')).toBe(false)
    fireEvent.click(screen.getByRole('button', { name: '请求链' }))
    expect(screen.getAllByRole('columnheader').some(th => th.textContent === '请求链')).toBe(true)
    expect(screen.getAllByText('auto').length).toBeGreaterThan(0)
    fireEvent.click(screen.getByRole('button', { name: /^列 / }))
  })

  it('条数下拉：切换 limit 后按新 URL 重新请求', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')
    const before = (globalThis.fetch as any).mock.calls.length

    fireEvent.change(screen.getAllByRole('combobox')[1], { target: { value: '500' } })
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.length).toBeGreaterThan(before)
    })
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/logs?limit=500'))).toBe(true)
  })

  it('多页日志：省略号、当前页、上/下一页、每页条数切换', async () => {
    const many = Array.from({ length: 500 }, (_, i) => ({
      id: `l${i}`, ts: '2026-11-29T16:00:00Z', model: `mock-model-${i}`,
      provider: 'deepseek', app_type: 'pi', downstream_key: '主密钥', session_id: '',
      input_tokens: 10, output_tokens: 5, cache_read_tokens: 2, cache_creation_tokens: 0,
      latency_ms: 100, ttft_ms: 50, status: 200, error: null,
    }))
    stubFetch({ logs: many })
    render(<Logs />)
    expect(await screen.findByText('显示 500 / 500 条')).toBeInTheDocument()
    expect(screen.getByText('mock-model-0')).toBeInTheDocument()
    expect(screen.getAllByText('…')).toHaveLength(1)

    for (let i = 0; i < 4; i++) fireEvent.click(screen.getByRole('button', { name: '›' }))
    expect(await screen.findByText('mock-model-200')).toBeInTheDocument()
    expect(screen.getAllByText('…')).toHaveLength(2)

    fireEvent.click(screen.getByRole('button', { name: '5' }))
    expect(screen.getByText('mock-model-200')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '‹' }))
    expect(await screen.findByText('mock-model-150')).toBeInTheDocument()

    // 末页：仍有前置省略号，但没有后置省略号
    for (let i = 0; i < 6; i++) fireEvent.click(screen.getByRole('button', { name: '›' }))
    expect(await screen.findByText('mock-model-450')).toBeInTheDocument()
    expect(screen.getAllByText('…')).toHaveLength(1)

    fireEvent.change(screen.getAllByRole('combobox')[2], { target: { value: '20' } })
    expect(await screen.findByText('mock-model-0')).toBeInTheDocument()
    expect(screen.queryByText('mock-model-20')).not.toBeInTheDocument()
    expect(screen.getByText('共 500 条')).toBeInTheDocument()
  })

  it('后端稀疏行：缺省字段显示 —/未知，不猜测来源也不伪造速率/命中率', async () => {
    stubFetch({ logs: [{}] })
    render(<Logs />)
    expect(await screen.findByText('显示 1 / 1 条')).toBeInTheDocument()
    expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(1)
    expect(screen.queryByText('gateway')).not.toBeInTheDocument()
    expect(screen.queryByText('#-')).not.toBeInTheDocument()
    expect(screen.queryByText('#8')).not.toBeInTheDocument()
    expect(screen.getByText('0 t/s')).toBeInTheDocument()
    expect(screen.getByText('-')).toBeInTheDocument()

    // 使用者列默认显示：稀疏行密钥为空时显示「未知」，不猜来源
    expect(screen.getByText('未知')).toBeInTheDocument()
    expect(screen.queryByText('主密钥')).not.toBeInTheDocument()
  })

  it('data.logs 缺失时按空列表处理', async () => {
    stubFetch({ logs: undefined })
    render(<Logs />)
    expect(await screen.findByText('显示 0 / 0 条')).toBeInTheDocument()
    expect(screen.getByText('没有日志')).toBeInTheDocument()
  })

  it('后端 error 无 message 时展示兜底文案', async () => {
    stubFetch({ error: {}, logs: [] })
    render(<Logs />)
    expect(await screen.findByText('后端错误')).toBeInTheDocument()
    expect(screen.getByText('日志加载失败')).toBeInTheDocument()
  })

  it('fetch 抛出非 Error 值时展示字符串形式错误', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw 'socket break' }))
    render(<Logs />)
    expect(await screen.findByText('日志加载失败')).toBeInTheDocument()
    expect(screen.getByText('socket break')).toBeInTheDocument()
  })

  it('切到系统日志：按 /api/system-logs 渲染网关事件', async () => {
    const sysRows = [
      { ts: '2026-12-04T10:00:00Z', level: 'info', event: 'startup', message: 'myapi-rs 已启动' },
      { ts: '2026-12-04T10:01:00Z', level: 'error', event: 'rollup', message: '写失败: disk full' },
    ]
    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).startsWith('/api/system-logs')) {
        return { ok: true, json: async () => ({ logs: sysRows }) }
      }
      return { ok: true, json: async () => ({ logs: [] }) }
    }))
    render(<Logs />)
    fireEvent.click(await screen.findByRole('button', { name: '系统日志' }))
    expect(await screen.findByText('myapi-rs 已启动')).toBeInTheDocument()
    expect(screen.getByText('startup')).toBeInTheDocument()
    expect(screen.getByText('写失败: disk full')).toBeInTheDocument()
    expect(screen.getAllByText('error').length).toBeGreaterThan(0)
  })
})
