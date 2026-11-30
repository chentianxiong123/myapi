import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Deploy from '@/pages/Deploy'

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
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('正常 mock API 返回真数据时渲染拓扑、概览与实例表', async () => {
    stubFetch()
    render(<Deploy />)

    expect(await screen.findByRole('heading', { name: '部署' })).toBeInTheDocument()
    expect(screen.getByText('gw-alpha')).toBeInTheDocument()
    expect(screen.getByText('10.0.0.1:8317')).toBeInTheDocument()
    expect(screen.getByText(':9090')).toBeInTheDocument()
    expect(screen.getByText(/每 15s/)).toBeInTheDocument()
    expect(screen.getAllByText(/12,?845/).length).toBeGreaterThan(0)
    expect(screen.getByText('3 实例')).toBeInTheDocument()
    expect(screen.getByDisplayValue(/error timeout http_502/)).toBeInTheDocument()
  })

  it('API 失败时回退示例实例，不显示假 API 数据', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Deploy />)

    expect(await screen.findByText('gw-phone')).toBeInTheDocument()
    expect(screen.getByText('gw-win11')).toBeInTheDocument()
    expect(screen.getByText('gw-pve')).toBeInTheDocument()
    expect(screen.getByText(':8380')).toBeInTheDocument()
    expect(screen.queryByText('gw-alpha')).not.toBeInTheDocument()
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
})
