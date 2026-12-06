import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react'
import Chat from '@/pages/Chat'

/** 按 URL 分发 mock fetch：模型列表 GET + 对话 POST（非流式） */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/model-routes': {
      chain: { candidates: [{ model: 'chat-model-a' }, { model: 'chat-model-b' }] },
    },
    '/v1/chat/completions': { choices: [{ message: { content: '你好，这是模拟回复' } }] },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, status: 200, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

const INPUT_PLACEHOLDER = '输入消息，Enter 发送，Shift+Enter 换行'

function lastCompletionCall() {
  const calls = (globalThis.fetch as any).mock.calls as any[]
  const matched = calls.filter(c => String(c[0]).startsWith('/v1/chat/completions'))
  return matched[matched.length - 1]
}

describe('Chat 页（在线测试 / 网关链路）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('mock API 真数据：渲染标题与 /api/model-routes 的模型下拉列表', async () => {
    stubFetch()
    render(<Chat />)
    expect(await screen.findByText('在线测试')).toBeInTheDocument()
    const select = await screen.findByRole('combobox')
    expect(select).toHaveValue('chain') // 链名排第一，自动选中
    expect(within(select).getByRole('option', { name: 'chat-model-b' })).toBeInTheDocument()
    expect(within(select).getByRole('option', { name: 'chat-model-a' })).toBeInTheDocument()
    expect(screen.getByText('发送一条消息测试模型连通性')).toBeInTheDocument()
  })

  it('API 失败/空数据：模型下拉显示（无模型），不造假数据', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).startsWith('/api/model-routes')) throw new Error('backend down')
      return { ok: true, json: async () => ({}) }
    }))
    render(<Chat />)
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/model-routes'))).toBe(true)
    })
    const select = screen.getByRole('combobox')
    expect(select).toHaveValue('')
    expect(screen.getByRole('option', { name: '（无模型）' })).toBeInTheDocument()
    // 源码 catch 分支曾塞进的 5 个示例模型都不应再出现（真实空态）
    for (const fake of ['deepseek-v4-flash', 'agnes-3.0-flash', 'gemini-3.5-flash-lite', 'hy4', 'sensenova-6.8-flash']) {
      expect(screen.queryByRole('option', { name: fake })).not.toBeInTheDocument()
    }
  })

  it('fetch 直接抛错同样落到真实空态，不塞假模型', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new Error('offline') }))
    render(<Chat />)
    const select = await screen.findByRole('combobox')
    await waitFor(() => expect(select).toHaveValue(''))
    expect(screen.getByRole('option', { name: '（无模型）' })).toBeInTheDocument()
    expect(screen.queryByRole('option', { name: 'deepseek-v4-flash' })).not.toBeInTheDocument()
  })

  it('交互：Enter 发送消息并展示用户消息与助手真回复，POST body 正确', async () => {
    stubFetch()
    render(<Chat />)
    await screen.findByRole('option', { name: 'chat-model-a' })
    const textarea = screen.getByPlaceholderText(INPUT_PLACEHOLDER)
    fireEvent.change(textarea, { target: { value: '你好' } })
    fireEvent.keyDown(textarea, { key: 'Enter' })

    expect(await screen.findByText('你好，这是模拟回复')).toBeInTheDocument()
    expect(screen.getByText('你好')).toBeInTheDocument()
    const call = lastCompletionCall()
    expect(call).toBeTruthy()
    expect(call[1].method).toBe('POST')
    const body = JSON.parse(call[1].body)
    expect(body.model).toBe('chain')
    expect(body.messages).toEqual([{ role: 'user', content: '你好' }])
    expect(body.stream).toBe(false)
  })

  it('交互：切换模型 + System Prompt 进入请求体', async () => {
    stubFetch()
    render(<Chat />)
    await screen.findByRole('option', { name: 'chat-model-b' })
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'chat-model-b' } })
    fireEvent.change(screen.getByPlaceholderText('你是一个有用的助手'), { target: { value: '你是测试助手' } })
    fireEvent.change(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { target: { value: '问题' } })
    fireEvent.keyDown(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { key: 'Enter' })
    expect(await screen.findByText('你好，这是模拟回复')).toBeInTheDocument()

    const body = JSON.parse(lastCompletionCall()[1].body)
    expect(body.model).toBe('chat-model-b')
    expect(body.messages).toEqual([
      { role: 'system', content: '你是测试助手' },
      { role: 'user', content: '问题' },
    ])
  })

  it('请求异常时把错误显示成助手消息，不伪造回复', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).startsWith('/api/model-routes')) {
        return { ok: true, json: async () => ({ chain: { candidates: [{ model: 'chat-model-a' }] } }) }
      }
      throw new Error('后端断线')
    }))
    render(<Chat />)
    await screen.findByRole('option', { name: 'chat-model-a' })
    fireEvent.change(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { target: { value: '测试' } })
    fireEvent.keyDown(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { key: 'Enter' })
    expect(await screen.findByText(/⚠ 错误：后端断线/)).toBeInTheDocument()
    expect(screen.queryByText('你好，这是模拟回复')).not.toBeInTheDocument()
  })

  it('交互：清空对话回到空态', async () => {
    stubFetch()
    render(<Chat />)
    await screen.findByRole('option', { name: 'chat-model-a' })
    fireEvent.change(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { target: { value: '你好' } })
    fireEvent.keyDown(screen.getByPlaceholderText(INPUT_PLACEHOLDER), { key: 'Enter' })
    await screen.findByText('你好，这是模拟回复')
    fireEvent.click(screen.getByRole('button', { name: '清空' }))
    expect(screen.queryByText('你好，这是模拟回复')).not.toBeInTheDocument()
    expect(screen.getByText('发送一条消息测试模型连通性')).toBeInTheDocument()
  })
})
