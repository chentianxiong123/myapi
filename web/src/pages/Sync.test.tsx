import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor, within } from '@testing-library/react'
import Sync from '@/pages/Sync'

/** 按 URL 分发 mock fetch：Sync 只GET一个配置端点，diff 是 POST */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/sync/config': {
      hosts: [mockHost],
      instances: { omp: [{ name: 'main', host: 'devbox', path: '~/.omp/models.yml' }] },
      agentConfig: {
        context_window: 128000, max_tokens: 8192, reasoning: true,
        default_input_modes: ['text'], image_models: [], include_models: [], exclude_models: [],
      },
    },
    '/api/sync/diff': { ok: true },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

const mockHost = {
  name: 'devbox',
  host: '10.0.0.5',
  port: 2222,
  user: 'tester',
  auth_type: 'key',
  key_path: '~/.ssh/id_test',
  password: '',
  ssh_alias: 'devbox',
  platform: 'unix',
  notes: '测试机',
}

describe('Sync 页（配置下发 / 主机 / Adapter 实例）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('mock API 真数据：渲染主机数与实例数、主机地址、Adapter 实例', async () => {
    stubFetch()
    render(<Sync />)
    expect(await screen.findByText(/1 台主机 · 1 个实例/)).toBeInTheDocument()
    expect(screen.getByText('配置下发')).toBeInTheDocument()
    expect(screen.getByDisplayValue('devbox')).toBeInTheDocument()
    expect(screen.getByText('10.0.0.5')).toBeInTheDocument()
    expect(screen.getByText('密钥')).toBeInTheDocument()
    expect(screen.getByText('omp')).toBeInTheDocument()
    expect(screen.getByText('1 台')).toBeInTheDocument()
    // agentConfig 也来自真数据
    expect(screen.getByDisplayValue('128000')).toBeInTheDocument()
    expect(screen.getByDisplayValue('8192')).toBeInTheDocument()
  })

  it('API 失败/空数据：显示 0 台主机，不造假数据', async () => {
    stubFetch({ '/api/sync/config': { ok: false, error: 'backend down' } })
    render(<Sync />)
    expect(await screen.findByText(/0 台主机 · 0 个实例/)).toBeInTheDocument()
    // 源码 catch 分支里的示例主机 win11 不应出现
    expect(screen.queryByDisplayValue('win11')).not.toBeInTheDocument()
    expect(screen.queryByText('192.168.31.12')).not.toBeInTheDocument()
    expect(screen.getByText('omp')).toBeInTheDocument()
    // 10 个 Adapter 都显示 0 台（单例查询会撞到多个）
    expect(screen.getAllByText('0 台')).toHaveLength(10)
    expect(screen.getByText('— 选择上方功能执行')).toBeInTheDocument()
  })

  it('展开主机后显示 SSH 详情，且字段可编辑', async () => {
    stubFetch()
    const { container } = render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    const toggle = screen.getAllByRole('button').find(b => b.className === 'text-gray-400')!
    fireEvent.click(toggle)
    expect(screen.getByText('IP / Hostname')).toBeInTheDocument()
    expect(screen.getByText('SSH 端口')).toBeInTheDocument()
    expect(screen.getByDisplayValue('2222')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('192.168.1.100'), { target: { value: '10.0.0.9' } })
    expect(screen.getByDisplayValue('10.0.0.9')).toBeInTheDocument()
    // auth_type=key 时渲染的是 SSH 密钥路径（"密码"只是 select 里始终存在的 option 文案）
    expect(screen.getByDisplayValue('~/.ssh/id_test')).toBeInTheDocument()
    expect(container).toBeTruthy()
  })

  it('交互：添加并删除主机', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /添加主机/ }))
    expect(await screen.findByText(/2 台主机 · 1 个实例/)).toBeInTheDocument()
    expect(screen.getAllByPlaceholderText('主机名')).toHaveLength(2)

    const trash = screen.getAllByRole('button').find(b => b.className.includes('text-red-500'))!
    fireEvent.click(trash)
    expect(await screen.findByText(/1 台主机 · 1 个实例/)).toBeInTheDocument()
  })

  it('交互：检查 Diff 调用 /api/sync/diff 并写日志', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /检查 Diff/ }))
    expect(await screen.findByText(/✓ diff 检查完成/)).toBeInTheDocument()
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/sync/diff'))).toBe(true)
  })

  it('交互：全部同步统计实例数并写日志', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /全部同步/ }))
    expect(await screen.findByText(/✓ 已同步 1 个实例/, {}, { timeout: 3000 })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /清空日志/ })).toBeInTheDocument()
  })

  it('交互：展开 Adapter 后可见实例与单点覆盖，单 Adapter 同步', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByText('omp'))
    expect(await screen.findByText('添加实例')).toBeInTheDocument()
    expect(screen.getByDisplayValue('main')).toBeInTheDocument()
    expect(screen.getByDisplayValue('~/.omp/models.yml')).toBeInTheDocument()
    expect(screen.getByText('单点覆盖')).toBeInTheDocument()
    // 10 个 Adapter 都有「同步」按钮，限定到 omp 那一行的按钮容器内
    const ompSyncBtn = within(screen.getByText('omp').parentElement!).getByRole('button', { name: '同步' })
    fireEvent.click(ompSyncBtn)
    expect(await screen.findByText(/✓ omp 已同步/, {}, { timeout: 3000 })).toBeInTheDocument()
  })
})
