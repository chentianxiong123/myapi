import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Config from '@/pages/Config'
import Toast from '@/components/Toast'

/** 网关配置真数据（字段严格对应 Config.tsx 读取的 data.config） */
const REAL_CONFIG = {
  providers: [{
    name: 'DeepSeek 官方',
    base_url: 'https://api.deepseek.com/v1',
    api_key: 'sk-real-deepseek-8888',
    models: [{ name: 'deepseek-chat', alias: 'deepseek-v4', weight: 8 }],
  }],
  routing: { strategy: 'latency-based', session_affinity: true, passthrough_headers: false },
}

/** 运行时参数真数据（字段对应 api.getSettings() → data.items 的 RuntimeSetting） */
const REAL_SETTINGS = {
  ok: true,
  items: [
    { key: 'log_level', label: '日志级别', default: 'info', value: 'info', desc: '运行时日志等级' },
    { key: 'retry_times', label: '重试次数', default: '3', value: '3', desc: '上游失败重试' },
  ],
}

function jsonRes(data: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    json: async () => data,
  }
}

/** 按 URL + method 分发 mock fetch，返回 mock 供断言调用参数 */
function stubFetch(opts: {
  config?: unknown
  configOk?: boolean
  configGetThrow?: boolean
  configPost?: { ok: boolean }
  settings?: unknown
  settingsOk?: boolean
  settingsPost?: { ok: boolean; error?: string }
  settingsPostThrowNonError?: unknown
  rejectAll?: boolean
} = {}) {
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    if (opts.rejectAll) throw new Error('backend down')
    const url = String(input)
    const method = init?.method ?? 'GET'
    if (url.startsWith('/api/config')) {
      if (method === 'POST') {
        return opts.configPost?.ok === false
          ? jsonRes({}, { ok: false, status: 500, statusText: 'Internal Server Error' })
          : jsonRes({ ok: true })
      }
      if (opts.configGetThrow) throw new Error('config endpoint down')
      return opts.configOk === false
        ? jsonRes({}, { ok: false, status: 503, statusText: 'Service Unavailable' })
        : jsonRes({ config: opts.config ?? REAL_CONFIG })
    }
    if (url.startsWith('/api/settings')) {
      if (method === 'POST') {
        if (opts.settingsPostThrowNonError !== undefined) throw opts.settingsPostThrowNonError
        return jsonRes(opts.settingsPost ?? { ok: true })
      }
      return opts.settingsOk === false
        ? jsonRes({}, { ok: false, status: 503, statusText: 'Service Unavailable' })
        : jsonRes(opts.settings ?? REAL_SETTINGS)
    }
    return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

describe('Config 页（网关配置 + 运行时参数）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('渲染 /api/config 真数据（Provider / 模型 / 路由策略）', async () => {
    stubFetch()
    render(<Config />)
    expect(await screen.findByText('Provider 管理')).toBeInTheDocument()
    expect(screen.getByDisplayValue('DeepSeek 官方')).toBeInTheDocument()
    expect(screen.getByDisplayValue('https://api.deepseek.com/v1')).toBeInTheDocument()
    expect(screen.getByDisplayValue('deepseek-v4')).toBeInTheDocument()
    expect(screen.getByText('路由策略')).toBeInTheDocument()
    const selects = screen.getAllByRole('combobox') as HTMLSelectElement[]
    expect(selects[0].value).toBe('latency-based')
    expect(selects[1].value).toBe('true')
    expect(selects[2].value).toBe('false')
  })

  it('渲染 /api/settings 运行时参数真数据（label / key / value / desc）', async () => {
    stubFetch()
    render(<Config />)
    expect(await screen.findByText('日志级别')).toBeInTheDocument()
    expect(screen.getByText('运行时参数')).toBeInTheDocument()
    expect(screen.getByText('log_level')).toBeInTheDocument()
    expect(screen.getByDisplayValue('info')).toBeInTheDocument()
    expect(screen.getByText('运行时日志等级')).toBeInTheDocument()
    expect(screen.getByText('重试次数')).toBeInTheDocument()
    expect(screen.getByDisplayValue('3')).toBeInTheDocument()
  })

  it('/api/config 失败时显示「未加载到配置」，不造假数据', async () => {
    const fetchMock = stubFetch({ configOk: false })
    render(<Config />)
    // 响应 ok:false 且无 data.config → 配置保持 null，显示诚实空态
    expect(await screen.findByText('未加载到配置')).toBeInTheDocument()
    expect(screen.queryByText('加载中…')).not.toBeInTheDocument()
    expect(screen.queryByText('Provider 管理')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
    expect(fetchMock.mock.calls.some((c: any[]) => String(c[0]).startsWith('/api/config'))).toBe(true)
  })

  it('/api/config 空响应/结构不完整时显示未加载到配置，不崩溃', async () => {
    stubFetch({ config: {} })
    const { unmount } = render(<Config />)
    expect(await screen.findByText('未加载到配置')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('DeepSeek 官方')).not.toBeInTheDocument()
    unmount()

    // 只有 config.providers、缺 routing：同样回落到诚实空态，而不是渲染时崩掉
    stubFetch({ config: { providers: [] } })
    render(<Config />)
    expect(await screen.findByText('未加载到配置')).toBeInTheDocument()
    expect(screen.queryByText('Provider 管理')).not.toBeInTheDocument()
  })

  it('/api/settings 失败时运行时参数显示诚实空态', async () => {
    stubFetch({ settingsOk: false })
    render(<Config />)
    // 先等 /api/config 真数据落地，再断言运行时参数的失败空态
    expect(await screen.findByDisplayValue('DeepSeek 官方')).toBeInTheDocument()
    expect(screen.getByText('Provider 管理')).toBeInTheDocument()
    expect(await screen.findByText('未加载到运行时参数（网关可能未启动）')).toBeInTheDocument()
    expect(screen.queryByText('日志级别')).not.toBeInTheDocument()
  })

  it('添加 / 编辑 / 删除 Provider 及切换路由策略', async () => {
    stubFetch()
    render(<Config />)
    await screen.findByDisplayValue('DeepSeek 官方')

    fireEvent.click(screen.getByRole('button', { name: /添加/ }))
    expect(screen.getAllByPlaceholderText('Provider 名称')).toHaveLength(2)
    fireEvent.change(screen.getAllByPlaceholderText('Provider 名称')[1], { target: { value: '新建供应商' } })
    expect(screen.getByDisplayValue('新建供应商')).toBeInTheDocument()

    fireEvent.change(screen.getAllByRole('combobox')[0], { target: { value: 'round-robin' } })
    expect((screen.getAllByRole('combobox')[0] as HTMLSelectElement).value).toBe('round-robin')

    const delButtons = document.querySelectorAll('button.text-red-500')
    expect(delButtons.length).toBeGreaterThan(0)
    fireEvent.click(delButtons[0])
    expect(screen.getAllByPlaceholderText('Provider 名称')).toHaveLength(1)
    expect(screen.queryByDisplayValue('DeepSeek 官方')).not.toBeInTheDocument()
  })

  it('保存配置按钮 POST /api/config 并提示成功', async () => {
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    await screen.findByDisplayValue('DeepSeek 官方')

    fireEvent.click(screen.getByRole('button', { name: /保存配置/ }))
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/config') && c[1]?.method === 'POST')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/config') && c[1]?.method === 'POST')!
    expect(JSON.parse(String(call[1]?.body ?? '')).config.providers[0].name).toBe('DeepSeek 官方')
    expect(await screen.findByText('配置已保存')).toBeInTheDocument()
  })

  it('运行时参数单项保存 POST /api/settings（重点覆盖）', async () => {
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志级别')).toBeInTheDocument()
    const saveButtons = screen.getAllByRole('button', { name: '保存' })
    expect(saveButtons).toHaveLength(2)
    expect(saveButtons[0]).toBeDisabled()

    fireEvent.change(screen.getByDisplayValue('info'), { target: { value: 'debug' } })
    expect(screen.getAllByRole('button', { name: '保存' })[0]).toBeEnabled()
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])

    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')!
    expect(JSON.parse(String(call[1]?.body ?? ''))).toEqual({ key: 'log_level', value: 'debug' })
    expect(await screen.findByText('已保存，重启网关后生效')).toBeInTheDocument()
  })

  it('运行时参数保存失败显示错误提示', async () => {
    stubFetch({ settingsPost: { ok: false, error: 'DB 只读' } })
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志级别')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('info'), { target: { value: 'debug' } })
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])
    expect(await screen.findByText('保存失败：DB 只读')).toBeInTheDocument()
  })

  it('/api/config 请求异常时保持空态，不加载源码内置假配置', async () => {
    stubFetch({ configGetThrow: true })
    render(<Config />)
    expect(await screen.findByText('未加载到配置')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('deepseek-flash')).not.toBeInTheDocument()
    expect(screen.queryByText('Provider 管理')).not.toBeInTheDocument()
  })

  it('点「重载」时若 API 失败，同样回落到诚实空态', async () => {
    stubFetch()
    render(<Config />)
    await screen.findByDisplayValue('DeepSeek 官方')

    stubFetch({ configGetThrow: true })
    fireEvent.click(screen.getByRole('button', { name: /重载/ }))
    expect(await screen.findByText('未加载到配置')).toBeInTheDocument()
    expect(screen.queryByText('Provider 管理')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('SenseNova')).not.toBeInTheDocument()
  })

  it('编辑 Base URL 与 API Key 输入框时更新配置值', async () => {
    stubFetch()
    render(<Config />)
    await screen.findByDisplayValue('DeepSeek 官方')

    fireEvent.change(screen.getByDisplayValue('https://api.deepseek.com/v1'), {
      target: { value: 'https://new.example.com/v1' },
    })
    expect(screen.getByDisplayValue('https://new.example.com/v1')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('sk-real-deepseek-8888'), {
      target: { value: 'sk-new-key' },
    })
    expect(screen.getByDisplayValue('sk-new-key')).toBeInTheDocument()
  })

  it('切换会话粘性与透传 Headers 下拉时更新路由配置', async () => {
    stubFetch()
    render(<Config />)
    await screen.findByDisplayValue('DeepSeek 官方')

    const selects = screen.getAllByRole('combobox') as HTMLSelectElement[]
    expect(selects[1].value).toBe('true')
    expect(selects[2].value).toBe('false')
    fireEvent.change(selects[1], { target: { value: 'false' } })
    fireEvent.change(selects[2], { target: { value: 'true' } })

    const after = screen.getAllByRole('combobox') as HTMLSelectElement[]
    expect(after[1].value).toBe('false')
    expect(after[2].value).toBe('true')
  })

  it('模型 alias 缺省 / 会话粘性为 false / 透传为 true 时渲染另一分支', async () => {
    stubFetch({
      config: {
        providers: [{
          name: 'NoAliasProvider',
          base_url: 'https://example.com/v1',
          api_key: 'sk-no-alias',
          models: [{ name: 'plain-model', weight: 3 }],
        }],
        routing: { strategy: 'round-robin', session_affinity: false, passthrough_headers: true },
      },
    })
    render(<Config />)
    expect(await screen.findByDisplayValue('NoAliasProvider')).toBeInTheDocument()

    const aliasInput = document.querySelector('input[placeholder="alias"]') as HTMLInputElement
    expect(aliasInput.value).toBe('')
    const selects = screen.getAllByRole('combobox') as HTMLSelectElement[]
    expect(selects[0].value).toBe('round-robin')
    expect(selects[1].value).toBe('false')
    expect(selects[2].value).toBe('true')
  })

  it('保存配置请求失败时提示保存失败', async () => {
    stubFetch({ configPost: { ok: false } })
    render(<><Config /><Toast /></>)
    await screen.findByDisplayValue('DeepSeek 官方')

    fireEvent.click(screen.getByRole('button', { name: /保存配置/ }))
    expect(await screen.findByText('保存失败')).toBeInTheDocument()
  })

  it('/api/settings 响应缺少 items 时回退空数组并显示空态', async () => {
    const fetchMock = stubFetch({ settings: { ok: true } })
    render(<Config />)
    await screen.findByDisplayValue('DeepSeek 官方')
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) => String(c[0]).startsWith('/api/settings'))).toBe(true)
    })
    expect(screen.getByText('未加载到运行时参数（网关可能未启动）')).toBeInTheDocument()
    expect(screen.queryByText('日志级别')).not.toBeInTheDocument()
  })

  it('运行时参数保存失败且无 error 字段时展示兜底文案', async () => {
    stubFetch({ settingsPost: { ok: false } })
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志级别')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('info'), { target: { value: 'debug' } })
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])
    expect(await screen.findByText('保存失败：保存失败')).toBeInTheDocument()
  })

  it('运行时参数保存抛出非 Error 时用 String(e) 展示', async () => {
    stubFetch({ settingsPostThrowNonError: 'string-error' })
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志级别')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('info'), { target: { value: 'debug' } })
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])
    expect(await screen.findByText('保存失败：string-error')).toBeInTheDocument()
  })
})
