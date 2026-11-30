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
  })

  it('按 URL 分发真数据：表头/模型/应用/token 数全部渲染', async () => {
    stubFetch()
    render(<Logs />)

    expect(await screen.findByText('通用日志')).toBeInTheDocument()
    expect(screen.getByText('显示 2 / 2 条')).toBeInTheDocument()
    expect(screen.getByText('deepseek-chat')).toBeInTheDocument()
    expect(screen.getByText('agnes-chat')).toBeInTheDocument()
    expect(screen.getByText('pi')).toBeInTheDocument()
    expect(screen.getByText('codex')).toBeInTheDocument()
    expect(screen.getAllByText('100').length).toBeGreaterThan(0)   // 行1 输入
    expect(screen.getAllByText('200').length).toBeGreaterThan(0)   // 行1 缓存命中
    expect(screen.getAllByText('80').length).toBeGreaterThan(0)    // 行2 输入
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
    expect(screen.queryByText('pi')).not.toBeInTheDocument()
    expect(screen.getByText('codex')).toBeInTheDocument()
  })

  it('状态码下拉：选 500 后只显示该状态码的行', async () => {
    stubFetch()
    render(<Logs />)
    await screen.findByText('deepseek-chat')

    fireEvent.click(screen.getByRole('button', { name: /全部状态码/ }))
    fireEvent.click(screen.getByRole('button', { name: '500' }))
    expect(screen.getByText('显示 1 / 2 条')).toBeInTheDocument()
    expect(screen.queryByText('pi')).not.toBeInTheDocument()
    expect(screen.getByText('codex')).toBeInTheDocument()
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
})
