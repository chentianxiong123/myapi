import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react'
import Deploy from '@/pages/Deploy'

// 页面里 toast() 与 clipboard 都是副作用，替换成 spy 以便断言各分支
const { toastMock, writeTextMock } = vi.hoisted(() => ({
  toastMock: vi.fn(),
  writeTextMock: vi.fn(),
}))
vi.mock('@/components/Toast', () => ({ toast: toastMock, default: () => null }))

const instances = [
  { id: 'i-a', name: 'gw-alpha', role: 'master', address: '10.0.0.1:8317', region: '机房A', status: 'running', cpu: 33, mem: 44, requests: 12345, heartbeatMs: 3000, sqlitePath: '/data/gateway.db' },
  { id: 'i-b', name: 'gw-beta', role: 'backup', address: '10.0.0.2:8317', region: 'win11', status: 'running', cpu: 10, mem: 20, requests: 500, heartbeatMs: 5000, sqlitePath: 'C:\\data\\gateway.db' },
  { id: 'i-c', name: 'gw-gamma', role: 'backup', address: '10.0.0.3:8317', region: 'pve', status: 'stopped', cpu: 0, mem: 0, requests: 0, heartbeatMs: 5000, sqlitePath: '/srv/gateway.db' },
]
const entry = { listen: 9090, readTimeout: 30, nextUpstream: 'error timeout http_502' }
const sync = {
  enabled: true, sourcePath: '/data/gateway.db', targetHost: '10.0.0.2',
  targetPath: 'C:\\data\\gateway.db', intervalSec: 15, lastSync: '2026-11-30T08:00:00Z',
}

/** 按 URL 分发 mock fetch，字段与 Deploy.tsx 实际读取的 instances/entry/sync 一致 */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/deploy/instances': { instances, entry, sync },
    '/api/deploy/sync-db': { ok: true, lastSync: '2026-11-30T09:00:00Z' },
    '/api/deploy/nginx-conf': { ok: true, conf: '# mock nginx conf\nupstream myapi {}' },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

describe('Deploy（部署页）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    toastMock.mockClear()
    writeTextMock.mockClear()
  })

  it('正常 mock API 返回真数据时渲染拓扑、概览与实例表', async () => {
    stubFetch()
    render(<Deploy />)

    expect(await screen.findByRole('heading', { name: '部署' })).toBeInTheDocument()
    expect(screen.getByText('gw-alpha')).toBeInTheDocument()
    expect(screen.getByText('10.0.0.1:8317')).toBeInTheDocument()
    expect(screen.getByText(':9090')).toBeInTheDocument()
    expect(screen.getByText(/每 15s/)).toBeInTheDocument()
    expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(5) // 总请求卡 + 每行 4 个指标列
    expect(screen.getByText('暂无指标端点')).toBeInTheDocument()
    expect(screen.getByText('3 实例')).toBeInTheDocument()
    expect(screen.getByDisplayValue(/error timeout http_502/)).toBeInTheDocument()
  })

  it('API 失败时显示空实例列表，不回退示例假数据', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Deploy />)

    expect(await screen.findByText('0 实例')).toBeInTheDocument()
    expect(screen.queryByText('gw-phone')).not.toBeInTheDocument()
    expect(screen.queryByText('gw-win11')).not.toBeInTheDocument()
    expect(screen.queryByText('gw-pve')).not.toBeInTheDocument()
    expect(screen.queryByText('192.168.31.213:8317')).not.toBeInTheDocument()
  })

  it('API 返回空数据时显示空实例列表（0 实例）', async () => {
    stubFetch({ '/api/deploy/instances': {} })
    render(<Deploy />)

    expect(await screen.findByRole('heading', { name: '部署' })).toBeInTheDocument()
    expect(screen.getByText('0 实例')).toBeInTheDocument()
    expect(screen.queryByText('gw-alpha')).not.toBeInTheDocument()
    expect(screen.queryByText('gw-phone')).not.toBeInTheDocument()
  })

  it('生成 Nginx 配置：PUT 保存 + GET 配置并显示 conf 文本', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    expect(await screen.findByText(/# mock nginx conf/)).toBeInTheDocument()
    const calls = (globalThis.fetch as any).mock.calls
    expect(calls.some((c: any[]) => String(c[0]).startsWith('/api/deploy/nginx-conf'))).toBe(true)
    expect(calls.some((c: any[]) => String(c[0]).startsWith('/api/deploy/instances') && c[1]?.method === 'PUT')).toBe(true)
  })

  it('立即同步按钮向 /api/deploy/sync-db 发 POST 请求', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => {
      expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/deploy/sync-db') && c[1]?.method === 'POST')).toBe(true)
    })
  })

  it('添加实例按钮使实例数从 3 变 4', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /添加实例/ }))
    expect(await screen.findByText('4 实例')).toBeInTheDocument()
  })

  it('保存按钮 PUT 保存配置并提示成功', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /^保存$/ }))
    await waitFor(() => {
      expect(toastMock).toHaveBeenCalledWith('部署配置已保存')
    })
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/deploy/instances') && c[1]?.method === 'PUT')).toBe(true)
  })

  it('保存失败（PUT 抛错）时展示真实错误并结束 busy', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string, init?: any) => {
      const url = typeof input === 'string' ? input : String(input)
      if (url.startsWith('/api/deploy/instances') && init?.method === 'PUT') throw new Error('PUT failed')
      return { ok: true, json: async () => ({ instances, entry, sync }) }
    }))
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    const saveBtn = screen.getByRole('button', { name: /^保存$/ })
    fireEvent.click(saveBtn)
    await waitFor(() => {
      expect(toastMock).toHaveBeenCalledWith('PUT failed')
    })
    expect(saveBtn).not.toBeDisabled()
  })

  it('立即同步失败时按后端 error 提示', async () => {
    stubFetch({ '/api/deploy/sync-db': { ok: false, error: '目标机不可达' } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('目标机不可达'))
  })

  it('立即同步失败且无 error 时提示同步失败', async () => {
    stubFetch({ '/api/deploy/sync-db': { ok: false } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('同步失败'))
  })

  it('立即同步成功但后端未返回 lastSync 时保持空态，不用本地时间伪造', async () => {
    stubFetch({ '/api/deploy/sync-db': { ok: true } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('SQLite 已同步到备用节点'))
    expect(screen.getByText(/上次同步：—/)).toBeInTheDocument()
  })

  it('API 未提供 sync.lastSync 时初始显示 —，不伪造「上次同步」时间', async () => {
    stubFetch({ '/api/deploy/instances': { instances, entry } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    expect(screen.getByText(/上次同步：—/)).toBeInTheDocument()
  })

  it('立即同步请求抛错时按 error.message 提示，无 message 时回退', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).startsWith('/api/deploy/sync-db')) throw new Error('连接超时')
      return { ok: true, json: async () => ({ instances, entry, sync }) }
    }))
    render(<Deploy />)
    await screen.findByText('gw-alpha')
    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('连接超时'))

    toastMock.mockClear()
    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).startsWith('/api/deploy/sync-db')) throw null
      return { ok: true, json: async () => ({ instances, entry, sync }) }
    }))
    fireEvent.click(screen.getByRole('button', { name: /立即同步/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('同步失败'))
  })

  it('生成 Nginx 配置失败（ok=false）时提示生成失败', async () => {
    stubFetch({ '/api/deploy/nginx-conf': { ok: false } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('生成失败'))
    expect(screen.queryByText('# mock nginx conf')).not.toBeInTheDocument()
  })

  it('生成 Nginx 配置抛错时按 error.message 提示，无 message 时回退', async () => {
    const stub = (err: unknown) => vi.stubGlobal('fetch', vi.fn(async (input: string, init?: any) => {
      const url = typeof input === 'string' ? input : String(input)
      if (url.startsWith('/api/deploy/nginx-conf')) throw err
      if (url.startsWith('/api/deploy/instances') && init?.method === 'PUT') return { ok: true, json: async () => ({}) }
      return { ok: true, json: async () => ({ instances, entry, sync }) }
    }))
    stub(new Error('生成异常'))
    render(<Deploy />)
    await screen.findByText('gw-alpha')
    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('生成异常'))
    expect(screen.getByRole('button', { name: /生成 Nginx 配置/ })).not.toBeDisabled()

    toastMock.mockClear()
    stub(null)
    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    await waitFor(() => expect(toastMock).toHaveBeenCalledWith('生成失败'))
  })

  it('复制按钮把生成的配置写入剪贴板并提示', async () => {
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true, value: { writeText: writeTextMock },
    })
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')
    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    await screen.findByText(/# mock nginx conf/)

    fireEvent.click(screen.getByRole('button', { name: '复制' }))
    expect(writeTextMock).toHaveBeenCalledWith('# mock nginx conf\nupstream myapi {}')
    expect(toastMock).toHaveBeenCalledWith('Nginx 配置已复制')
  })

  it('下载按钮创建 Blob URL、触发下载链接点击并释放 URL', async () => {
    if (typeof URL.createObjectURL !== 'function') {
      Object.defineProperty(URL, 'createObjectURL', { configurable: true, writable: true, value: vi.fn() })
    }
    const createSpy = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:mock')
    const revokeSpy = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {})
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')
    fireEvent.click(screen.getByRole('button', { name: /生成 Nginx 配置/ }))
    await screen.findByText(/# mock nginx conf/)

    fireEvent.click(screen.getByRole('button', { name: '下载' }))
    expect(createSpy).toHaveBeenCalled()
    expect(clickSpy).toHaveBeenCalled()
    expect(revokeSpy).toHaveBeenCalledWith('blob:mock')
  })

  it('固定入口与同步字段可编辑，数字边界 0 回退默认值，并可停用同步', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    const nums = screen.getAllByRole('spinbutton')
    expect(nums).toHaveLength(3)
    fireEvent.change(nums[0], { target: { value: '9999' } })
    expect(nums[0]).toHaveValue(9999)
    fireEvent.change(nums[0], { target: { value: '0' } })
    expect(nums[0]).toHaveValue(18345)
    fireEvent.change(nums[1], { target: { value: '60' } })
    expect(nums[1]).toHaveValue(60)
    fireEvent.change(nums[1], { target: { value: '0' } })
    expect(nums[1]).toHaveValue(120)
    fireEvent.change(nums[2], { target: { value: '30' } })
    expect(nums[2]).toHaveValue(30)
    fireEvent.change(nums[2], { target: { value: '0' } })
    expect(nums[2]).toHaveValue(60)

    fireEvent.change(screen.getByDisplayValue('error timeout http_502'), {
      target: { value: 'error timeout http_500' },
    })
    expect(screen.getByDisplayValue('error timeout http_500')).toBeInTheDocument()
    fireEvent.change(screen.getByDisplayValue('/data/gateway.db'), { target: { value: '/new/gateway.db' } })
    fireEvent.change(screen.getByDisplayValue('10.0.0.2'), { target: { value: '10.0.0.9' } })
    fireEvent.change(screen.getByDisplayValue('C:\\data\\gateway.db'), { target: { value: 'D:\\data\\gateway.db' } })
    expect(screen.getByDisplayValue('/new/gateway.db')).toBeInTheDocument()
    expect(screen.getByDisplayValue('10.0.0.9')).toBeInTheDocument()
    expect(screen.getByDisplayValue('D:\\data\\gateway.db')).toBeInTheDocument()

    const enabled = screen.getByRole('checkbox')
    expect(enabled).toBeChecked()
    expect(screen.getByText(/每 60s/)).toBeInTheDocument()
    fireEvent.click(enabled)
    expect(screen.getByText('未启用')).toBeInTheDocument()
    fireEvent.click(enabled)
    expect(screen.getByText(/每 60s/)).toBeInTheDocument()
  })

  it('sync.lastSync 为空时显示占位符', async () => {
    stubFetch({ '/api/deploy/instances': { instances, entry, sync: { ...sync, lastSync: '' } } })
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    expect(screen.getByText(/上次同步：—/)).toBeInTheDocument()
  })

  it('实例字段可编辑，状态可切到降级，实例可删除', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.change(screen.getByDisplayValue('gw-alpha'), { target: { value: 'gw-alpha-2' } })
    expect(screen.getByDisplayValue('gw-alpha-2')).toBeInTheDocument()
    fireEvent.change(screen.getByDisplayValue('10.0.0.1:8317'), { target: { value: '10.9.9.9:8317' } })
    expect(screen.getByDisplayValue('10.9.9.9:8317')).toBeInTheDocument()

    const selects = screen.getAllByRole('combobox')
    expect(selects).toHaveLength(6)
    fireEvent.change(selects[0], { target: { value: 'backup' } })
    expect(selects[0]).toHaveValue('backup')
    fireEvent.change(selects[1], { target: { value: 'degraded' } })
    expect(selects[1]).toHaveValue('degraded')

    const row = screen.getByDisplayValue('gw-alpha-2').closest('tr')!
    fireEvent.click(within(row).getByRole('button'))
    expect(screen.getByText('2 实例')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('gw-alpha-2')).not.toBeInTheDocument()
  })

  it('StatusBar 的清空日志按钮可点击（onClear 回调）', async () => {
    stubFetch()
    render(<Deploy />)
    await screen.findByText('gw-alpha')

    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
  })
})
