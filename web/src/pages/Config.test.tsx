import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Config from '@/pages/Config'
import Toast from '@/components/Toast'

/** 运行时参数真数据（对应 api.getSettings() → data.items，含 type） */
const REAL_SETTINGS = {
  ok: true,
  items: [
    { key: 'log_retention_days', label: '日志保留天数', default: '30', value: '30', desc: '超期明细聚合后删除', type: 'number' },
    { key: 'rectifier_enabled', label: '请求整流器', default: 'true', value: 'true', desc: '上游参数不兼容时自动降级', type: 'bool' },
    { key: 'request_log_mode', label: '请求日志(三态)', default: 'all', value: 'all', desc: 'all/errors_only/off', type: 'text' },
    { key: 'panel_password', label: '面板登录密码', default: '', value: '', desc: '设置后面板需登录', type: 'password' },
    { key: 'header_passthrough', label: '透传 Headers 默认规则', default: '', value: '', desc: '供应商未配时用', type: 'text' },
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

function stubFetch(opts: {
  settings?: unknown
  settingsOk?: boolean
  settingsPost?: { ok: boolean; error?: string }
} = {}) {
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    const url = String(input)
    const method = init?.method ?? 'GET'
    if (url.startsWith('/api/settings')) {
      if (method === 'POST') return jsonRes(opts.settingsPost ?? { ok: true })
      return opts.settingsOk === false
        ? jsonRes({}, { ok: false, status: 503, statusText: 'Service Unavailable' })
        : jsonRes(opts.settings ?? REAL_SETTINGS)
    }
    return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

describe('Config 页（运行时配置）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('渲染运行时参数真数据（label / key / value / desc）', async () => {
    stubFetch()
    render(<Config />)
    expect(await screen.findByText('运行时参数')).toBeInTheDocument()
    expect(screen.getByText('日志保留天数')).toBeInTheDocument()
    expect(screen.getByText('log_retention_days')).toBeInTheDocument()
    expect(screen.getByDisplayValue('30')).toBeInTheDocument()
    expect(screen.getByText('超期明细聚合后删除')).toBeInTheDocument()
    expect(screen.getByText('透传 Headers 默认规则')).toBeInTheDocument()
    expect(screen.getByText('header_passthrough')).toBeInTheDocument()
  })

  it('开关（bool）渲染为切换按钮；密码项渲染为密码框', async () => {
    stubFetch()
    render(<Config />)
    // 开关：aria-label = 请求整流器
    const toggle = await screen.findByRole('button', { name: '请求整流器' })
    expect(toggle).toBeInTheDocument()
    // 密码框：type=password（多个空值输入中找 password 那个）
    const pwd = screen.getAllByDisplayValue('').find(el => (el as HTMLInputElement).type === 'password')
    expect(pwd).toBeDefined()
  })

  it('编辑请求日志三态 → POST /api/settings 提交 errors_only', async () => {
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    await screen.findByText('请求日志(三态)')
    fireEvent.change(screen.getByDisplayValue('all'), { target: { value: 'errors_only' } })
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[2])
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')!
    expect(JSON.parse(String(call[1]?.body ?? ''))).toEqual({ key: 'request_log_mode', value: 'errors_only' })
    expect(await screen.findByText('已保存，重启网关后生效')).toBeInTheDocument()
  })

  it('单项保存 POST /api/settings 提交 key/value', async () => {
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志保留天数')).toBeInTheDocument()
    const saveButtons = screen.getAllByRole('button', { name: '保存' })
    expect(saveButtons[0]).toBeDisabled()

    fireEvent.change(screen.getByDisplayValue('30'), { target: { value: '7' } })
    expect(screen.getAllByRole('button', { name: '保存' })[0]).toBeEnabled()
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/settings') && c[1]?.method === 'POST')!
    expect(JSON.parse(String(call[1]?.body ?? ''))).toEqual({ key: 'log_retention_days', value: '7' })
    expect(await screen.findByText('已保存，重启网关后生效')).toBeInTheDocument()
  })

  it('保存失败显示错误提示', async () => {
    stubFetch({ settingsPost: { ok: false, error: 'DB 只读' } })
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('日志保留天数')).toBeInTheDocument()
    fireEvent.change(screen.getByDisplayValue('30'), { target: { value: '7' } })
    fireEvent.click(screen.getAllByRole('button', { name: '保存' })[0])
    expect(await screen.findByText('保存失败：DB 只读')).toBeInTheDocument()
  })

  it('/api/settings 失败时显示诚实空态', async () => {
    stubFetch({ settingsOk: false })
    render(<Config />)
    expect(await screen.findByText('未加载到运行时参数（网关可能未启动）')).toBeInTheDocument()
    expect(screen.queryByText('日志保留天数')).not.toBeInTheDocument()
  })

  it('恢复默认设置 → POST /api/settings/reset', async () => {
    vi.stubGlobal('confirm', vi.fn(() => true))
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('恢复默认设置')).toBeInTheDocument()
    fireEvent.click(screen.getByText('恢复默认设置'))
    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/settings/reset') && c[1]?.method === 'POST')).toBe(true)
    })
    expect(await screen.findByText('已恢复默认设置')).toBeInTheDocument()
  })

  it('恢复默认设置取消不请求', async () => {
    vi.stubGlobal('confirm', vi.fn(() => false))
    const fetchMock = stubFetch()
    render(<><Config /><Toast /></>)
    expect(await screen.findByText('恢复默认设置')).toBeInTheDocument()
    fireEvent.click(screen.getByText('恢复默认设置'))
    expect(fetchMock.mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/settings/reset'))).toBe(false)
  })
})
