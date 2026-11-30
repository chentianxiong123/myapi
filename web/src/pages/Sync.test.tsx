import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, within } from '@testing-library/react'
import Sync from '@/pages/Sync'

/**
 * 后端 GET /api/sync/config 的真实形状：{ok, config: <myapi-config.yaml 解析对象>}
 * config 里是 hosts 映射 + adapter_instances 映射 + myapi（不是顶层 hosts/instances/agentConfig）
 */
const mockConfig = {
  myapi: {
    context_window: 128000, max_tokens: 8192, reasoning: true,
    default_input_modes: ['text'], image_models: [], include_models: [], exclude_models: [],
  },
  hosts: { devbox: { ssh: 'tester@10.0.0.5:2222', platform: 'unix' } },
  adapter_instances: { omp: [{ name: 'main', host: 'devbox', path: '~/.omp/models.yml' }] },
}

/** 按 URL 分发 mock fetch：config GET、diff POST、apply POST */
function stubFetch(overrides: Record<string, unknown> = {}) {
  const routes: Record<string, unknown> = {
    '/api/sync/config': { ok: true, config: mockConfig },
    '/api/sync/diff': { ok: true },
    '/api/apply': { ok: true, result: { applied: ['devbox'] } },
    ...overrides,
  }
  vi.stubGlobal('fetch', vi.fn(async (input: string, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : String(input)
    const key = Object.keys(routes).find(k => url.startsWith(k))
    if (key) return { ok: true, status: 200, statusText: 'OK', json: async () => routes[key] }
    return { ok: false, status: 404, statusText: 'Not Found', json: async () => ({}) }
  }))
}

/** 页面里的 select 都没绑 label，按 option 文案定位 */
function selectWithOption(optionText: string): HTMLSelectElement {
  return screen.getAllByRole('combobox').find(s =>
    Array.from((s as HTMLSelectElement).options).some(o => o.textContent === optionText)
  ) as HTMLSelectElement
}

/** 定位某个 Adapter 的外层容器（名称 span → 折叠按钮 → 外层 div） */
function adapterBox(name: string): HTMLElement {
  const span = screen.getAllByText(name).find(e => e.tagName === 'SPAN')!
  return span.parentElement!.parentElement as HTMLElement
}

/** 渲染 mock 配置并等待加载完成 */
async function renderSync() {
  stubFetch()
  render(<Sync />)
  await screen.findByText(/1 台主机 · 1 个实例/)
}

describe('Sync 页（配置下发 / 主机 / Adapter 实例）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('真实 API 数据：从 data.config 映射主机数/实例数、主机地址、Adapter 实例与 myapi 配置', async () => {
    stubFetch()
    render(<Sync />)
    expect(await screen.findByText(/1 台主机 · 1 个实例/)).toBeInTheDocument()
    expect(screen.getByText('配置下发')).toBeInTheDocument()
    expect(screen.getByDisplayValue('devbox')).toBeInTheDocument()
    expect(screen.getByText('10.0.0.5')).toBeInTheDocument()
    expect(screen.getByText('密钥')).toBeInTheDocument()
    expect(screen.getByText('omp')).toBeInTheDocument()
    expect(screen.getByText('1 台')).toBeInTheDocument()
    // context_window / max_tokens 来自 config.myapi
    expect(screen.getByDisplayValue('128000')).toBeInTheDocument()
    expect(screen.getByDisplayValue('8192')).toBeInTheDocument()
  })

  it('字段名回归：旧顶层 hosts/instances/agentConfig 不再被读取', async () => {
    stubFetch({
      '/api/sync/config': {
        ok: true,
        hosts: [{ name: 'devbox', host: '10.0.0.5' }],
        instances: { omp: [{ name: 'main', host: 'devbox', path: '~/.omp/models.yml' }] },
        agentConfig: { context_window: 999999, max_tokens: 7777 },
      },
    })
    render(<Sync />)
    expect(await screen.findByText(/0 台主机 · 0 个实例/)).toBeInTheDocument()
    expect(screen.queryByDisplayValue('devbox')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('999999')).not.toBeInTheDocument()
    expect(screen.getByDisplayValue('256000')).toBeInTheDocument() // UI 默认，不是后端数据
  })

  it('config 为 JSON 字符串时也能解析映射', async () => {
    stubFetch({ '/api/sync/config': { ok: true, config: JSON.stringify(mockConfig) } })
    render(<Sync />)
    expect(await screen.findByText(/1 台主机 · 1 个实例/)).toBeInTheDocument()
    expect(screen.getByDisplayValue('devbox')).toBeInTheDocument()
    expect(screen.getByDisplayValue('128000')).toBeInTheDocument()
  })

  it('config 为空对象 / ok:false / HTTP 错误：显示 0 台主机，不造假数据', async () => {
    stubFetch({ '/api/sync/config': { ok: true, config: {} } })
    render(<Sync />)
    expect(await screen.findByText(/0 台主机 · 0 个实例/)).toBeInTheDocument()
    expect(screen.queryByDisplayValue('win11')).not.toBeInTheDocument()
    expect(screen.queryByText('192.168.31.12')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('devbox')).not.toBeInTheDocument()
    // 10 个 Adapter 都显示 0 台
    expect(screen.getAllByText('0 台')).toHaveLength(10)
    expect(screen.getByText('— 选择上方功能执行')).toBeInTheDocument()
  })

  it('ok:false 的 config 响应同样落到空态', async () => {
    stubFetch({ '/api/sync/config': { ok: false, error: 'backend down' } })
    render(<Sync />)
    expect(await screen.findByText(/0 台主机 · 0 个实例/)).toBeInTheDocument()
    expect(screen.queryByDisplayValue('devbox')).not.toBeInTheDocument()
  })

  it('展开主机后显示由 ssh 串解析出的用户名/地址/端口，且字段可编辑', async () => {
    stubFetch()
    const { container } = render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    const toggle = screen.getAllByRole('button').find(b => b.className === 'text-gray-400')!
    fireEvent.click(toggle)
    expect(screen.getByText('IP / Hostname')).toBeInTheDocument()
    expect(screen.getByText('SSH 端口')).toBeInTheDocument()
    expect(screen.getByDisplayValue('2222')).toBeInTheDocument()
    expect(screen.getByDisplayValue('tester')).toBeInTheDocument()
    expect(screen.getByDisplayValue('tester@10.0.0.5:2222')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('192.168.1.100'), { target: { value: '10.0.0.9' } })
    expect(screen.getByDisplayValue('10.0.0.9')).toBeInTheDocument()
    // auth_type 来自 key_path 兜底（默认密钥认证）
    expect(screen.getByDisplayValue('~/.ssh/id_ed25519')).toBeInTheDocument()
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

  it('交互：检查 Diff 调用 /api/sync/diff 并写真实返回日志', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /检查 Diff/ }))
    expect(await screen.findByText(/✓ diff 检查完成/)).toBeInTheDocument()
    expect((globalThis.fetch as any).mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/sync/diff'))).toBe(true)
  })

  it('全部同步真实 POST /api/apply，展示后端返回，不再伪造"已同步 N 个实例"', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /全部同步/ }))
    expect(await screen.findByText(/✓ \/api\/apply 成功/)).toBeInTheDocument()
    expect(screen.getByText(/后端返回 \{"applied":\["devbox"\]}/)).toBeInTheDocument()
    expect(screen.queryByText(/✓ 已同步 \d+ 个实例/)).not.toBeInTheDocument()
    const call = (globalThis.fetch as any).mock.calls.find((c: any[]) => String(c[0]) === '/api/apply')
    expect(call[1].method).toBe('POST')
    expect(JSON.parse(call[1].body)).toEqual({})
    expect(screen.getByRole('button', { name: /清空日志/ })).toBeInTheDocument()
  })

  it('单 Adapter 同步 POST /api/apply 带 adapter 参数，展示后端返回', async () => {
    stubFetch()
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByText('omp'))
    expect(await screen.findByText('添加实例')).toBeInTheDocument()
    expect(screen.getByDisplayValue('main')).toBeInTheDocument()
    expect(screen.getByDisplayValue('~/.omp/models.yml')).toBeInTheDocument()
    expect(screen.getByText('单点覆盖')).toBeInTheDocument()

    const ompSyncBtn = within(screen.getByText('omp').parentElement!).getByRole('button', { name: '同步' })
    fireEvent.click(ompSyncBtn)
    expect(await screen.findByText(/✓ \/api\/apply 成功/)).toBeInTheDocument()
    expect(screen.queryByText(/✓ omp 已同步/)).not.toBeInTheDocument()
    const call = (globalThis.fetch as any).mock.calls.find((c: any[]) => String(c[0]) === '/api/apply')
    expect(JSON.parse(call[1].body)).toEqual({ adapter: 'omp' })
  })

  it('/api/apply 返回 ok:false 时展示真实错误，不报成功', async () => {
    stubFetch({ '/api/apply': { ok: false, error: '下发失败：目标不可达' } })
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /全部同步/ }))
    expect(await screen.findByText(/⚠ 全部同步失败：下发失败：目标不可达/)).toBeInTheDocument()
    expect(screen.queryByText(/✓ \/api\/apply 成功/)).not.toBeInTheDocument()
  })

  it('/api/apply 抛错时展示真实异常信息', async () => {
    vi.stubGlobal('fetch', vi.fn(async (input: string, init?: RequestInit) => {
      const url = String(input)
      if (url === '/api/apply') throw new Error('apply offline')
      if (url.startsWith('/api/sync/config')) return { ok: true, json: async () => ({ ok: true, config: mockConfig }) }
      return { ok: true, json: async () => ({ ok: true }) }
    }))
    render(<Sync />)
    await screen.findByText(/1 台主机 · 1 个实例/)
    fireEvent.click(screen.getByRole('button', { name: /全部同步/ }))
    expect(await screen.findByText(/⚠ 全部同步请求失败：apply offline/)).toBeInTheDocument()
  })

  it('fetch 抛错：走 catch 分支保持真实空态，不渲染旧示例主机与实例', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new Error('offline') }))
    render(<Sync />)
    expect(await screen.findByText(/0 台主机 · 0 个实例/)).toBeInTheDocument()
    expect(screen.queryByDisplayValue('win11')).not.toBeInTheDocument()
    expect(screen.queryByText('192.168.31.12')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('localhost')).not.toBeInTheDocument()
    expect(screen.queryByDisplayValue('devbox')).not.toBeInTheDocument()
  })

  it('主机：头部改名、展开后全字段编辑、切换密码认证、平台、删除', async () => {
    await renderSync()
    fireEvent.change(screen.getByPlaceholderText('主机名'), { target: { value: 'devbox2' } })
    expect(screen.getByDisplayValue('devbox2')).toBeInTheDocument()

    const toggle = screen.getAllByRole('button').find(b => b.className === 'text-gray-400')!
    fireEvent.click(toggle)
    expect(await screen.findByText('IP / Hostname')).toBeInTheDocument()

    const detailName = screen.getAllByDisplayValue('devbox2')[1]
    fireEvent.change(detailName, { target: { value: 'devbox3' } })
    fireEvent.change(screen.getByPlaceholderText('192.168.1.100'), { target: { value: '10.0.0.9' } })
    fireEvent.change(screen.getByDisplayValue('2222'), { target: { value: '2223' } })
    fireEvent.change(screen.getByPlaceholderText('root'), { target: { value: 'admin' } })
    fireEvent.change(screen.getByPlaceholderText('~/.ssh/id_ed25519'), {
      target: { value: '~/.ssh/custom_key' },
    })
    fireEvent.change(screen.getByPlaceholderText('如 win11'), { target: { value: 'devbox-alias' } })
    fireEvent.change(selectWithOption('Linux / Unix'), { target: { value: 'win' } })
    fireEvent.change(screen.getByPlaceholderText('备注...'), { target: { value: '新备注' } })
    expect(screen.getAllByDisplayValue('devbox3')).toHaveLength(2)
    expect(screen.getByDisplayValue('10.0.0.9')).toBeInTheDocument()
    expect(screen.getByDisplayValue('2223')).toBeInTheDocument()
    expect(screen.getByDisplayValue('admin')).toBeInTheDocument()
    expect(screen.getByDisplayValue('~/.ssh/custom_key')).toBeInTheDocument()
    expect(screen.getByDisplayValue('devbox-alias')).toBeInTheDocument()
    expect(screen.getByDisplayValue('新备注')).toBeInTheDocument()

    fireEvent.change(selectWithOption('SSH 密钥'), { target: { value: 'password' } })
    const pwd = document.querySelector('input[type="password"]') as HTMLInputElement
    expect(pwd).toBeInTheDocument()
    fireEvent.change(pwd, { target: { value: 's3cr3t' } })
    expect(screen.getByDisplayValue('s3cr3t')).toBeInTheDocument()

    const header = screen.getByPlaceholderText('主机名').parentElement as HTMLElement
    fireEvent.click(within(header).getAllByRole('button').find(b => b.className.includes('text-red-500'))!)
    expect(await screen.findByText(/0 台主机 · 1 个实例/)).toBeInTheDocument()
  })

  it('全局 Agent 配置：改全部字段后可重置回默认值', async () => {
    await renderSync()
    fireEvent.change(screen.getByDisplayValue('128000'), { target: { value: '999999' } })
    fireEvent.change(screen.getByDisplayValue('8192'), { target: { value: '4096' } })
    fireEvent.change(selectWithOption('否'), { target: { value: 'false' } })
    fireEvent.change(screen.getByPlaceholderText('text'), { target: { value: 'text, audio' } })
    fireEvent.change(screen.getByPlaceholderText('* 或 sensenova-*'), { target: { value: 'gpt-*' } })
    fireEvent.change(screen.getByPlaceholderText('留空 = 全部'), { target: { value: 'a, b' } })
    fireEvent.change(screen.getByPlaceholderText('如 *.preview'), { target: { value: '*.preview' } })
    expect(screen.getByDisplayValue('999999')).toBeInTheDocument()
    expect(screen.getByDisplayValue('4096')).toBeInTheDocument()
    expect(screen.getByDisplayValue('text, audio')).toBeInTheDocument()
    expect(screen.getByDisplayValue('gpt-*')).toBeInTheDocument()
    expect(screen.getByDisplayValue('a, b')).toBeInTheDocument()
    expect(screen.getByDisplayValue('*.preview')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '重置' }))
    expect(screen.getByDisplayValue('256000')).toBeInTheDocument()
    expect(screen.getByDisplayValue('16384')).toBeInTheDocument()
  })

  it('Adapter 实例：改名/换主机/改路径/添加/删除', async () => {
    await renderSync()
    fireEvent.click(screen.getByText('omp'))
    expect(await screen.findByText('添加实例')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('main'), { target: { value: 'main2' } })
    fireEvent.change(screen.getByDisplayValue('~/.omp/models.yml'), {
      target: { value: '~/new/models.yml' },
    })
    fireEvent.change(selectWithOption('选择主机'), { target: { value: 'devbox' } })
    expect(screen.getByDisplayValue('main2')).toBeInTheDocument()
    expect(screen.getByDisplayValue('~/new/models.yml')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /添加实例/ }))
    expect(screen.getAllByPlaceholderText('实例名')).toHaveLength(2)
    expect(await screen.findByText(/1 台主机 · 2 个实例/)).toBeInTheDocument()

    const row = screen.getByDisplayValue('main2').closest('tr') as HTMLElement
    fireEvent.click(within(row).getByRole('button'))
    expect(screen.queryByDisplayValue('main2')).not.toBeInTheDocument()
    expect(await screen.findByText(/1 台主机 · 1 个实例/)).toBeInTheDocument()
  })

  it('单点覆盖：展开/启用/改字段/清空回退/禁用 + codex 专属字段', async () => {
    await renderSync()
    fireEvent.click(screen.getByText('omp'))
    expect(await screen.findByText('单点覆盖')).toBeInTheDocument()

    const header = screen.getByText('单点覆盖').parentElement as HTMLElement
    fireEvent.click(within(header).getAllByRole('button')[0])
    expect(screen.getByText(/未启用——此工具使用全局默认值/)).toBeInTheDocument()

    const enableCb = within(header).getByRole('checkbox')
    fireEvent.click(enableCb)
    expect(enableCb).toBeChecked()
    expect(screen.getByText(/1 个已覆盖/)).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('全局 128000'), { target: { value: '200000' } })
    fireEvent.change(screen.getByPlaceholderText('全局 8192'), { target: { value: '4096' } })
    const reasoningOverride = selectWithOption('用全局')
    fireEvent.change(reasoningOverride, { target: { value: 'true' } })
    fireEvent.change(screen.getByPlaceholderText('全局 text'), {
      target: { value: 'text, audio' },
    })
    expect(screen.getByDisplayValue('200000')).toBeInTheDocument()
    expect(screen.getByDisplayValue('4096')).toBeInTheDocument()
    expect(screen.getByDisplayValue('text, audio')).toBeInTheDocument()

    fireEvent.change(screen.getByPlaceholderText('全局 128000'), { target: { value: '' } })
    fireEvent.change(reasoningOverride, { target: { value: '' } })
    expect((screen.getByPlaceholderText('全局 128000') as HTMLInputElement).value).toBe('')

    fireEvent.click(enableCb)
    expect(enableCb).not.toBeChecked()
    expect(screen.getByText(/0 个已覆盖/)).toBeInTheDocument()
    expect(screen.getByText(/未启用——此工具使用全局默认值/)).toBeInTheDocument()
  })

  it('codex 单点覆盖：启用后显示专属自动压缩阈值字段', async () => {
    await renderSync()
    fireEvent.click(screen.getByText('codex'))
    const header = within(adapterBox('codex')).getByText('单点覆盖').parentElement as HTMLElement
    fireEvent.click(within(header).getAllByRole('button')[0])
    fireEvent.click(within(header).getByRole('checkbox'))
    expect(screen.getByPlaceholderText('如 200000')).toBeInTheDocument()
    fireEvent.change(screen.getByPlaceholderText('如 200000'), { target: { value: '180000' } })
    expect(screen.getByDisplayValue('180000')).toBeInTheDocument()
  })

  it('边界：展开再折叠、空实例 adapter 添加实例、数字输入清空走默认值', async () => {
    await renderSync()
    const hostToggle = screen.getAllByRole('button').find(b => b.className === 'text-gray-400')!
    fireEvent.click(hostToggle)
    expect(await screen.findByText('IP / Hostname')).toBeInTheDocument()
    fireEvent.click(hostToggle)
    expect(screen.queryByText('IP / Hostname')).not.toBeInTheDocument()

    fireEvent.click(screen.getByText('pi'))
    expect(await within(adapterBox('pi')).findByText('添加实例')).toBeInTheDocument()
    fireEvent.click(within(adapterBox('pi')).getByRole('button', { name: /添加实例/ }))
    expect(within(adapterBox('pi')).getAllByPlaceholderText('实例名')).toHaveLength(1)
    fireEvent.click(screen.getByText('pi'))
    expect(within(adapterBox('pi')).queryByText('添加实例')).not.toBeInTheDocument()

    fireEvent.click(screen.getByText('omp'))
    const overrideHeader = within(adapterBox('omp')).getByText('单点覆盖').parentElement as HTMLElement
    const overrideToggle = within(overrideHeader).getAllByRole('button')[0]
    fireEvent.click(overrideToggle)
    expect(within(adapterBox('omp')).getByText(/未启用——此工具使用全局默认值/)).toBeInTheDocument()
    fireEvent.click(overrideToggle)
    expect(within(adapterBox('omp')).queryByText(/未启用——此工具使用全局默认值/)).not.toBeInTheDocument()

    fireEvent.click(hostToggle)
    fireEvent.change(screen.getByDisplayValue('2222'), { target: { value: '' } })
    expect(screen.getByDisplayValue('22')).toBeInTheDocument()
    fireEvent.change(screen.getByDisplayValue('128000'), { target: { value: '' } })
    expect(screen.getByDisplayValue('0')).toBeInTheDocument()
    fireEvent.change(screen.getByDisplayValue('8192'), { target: { value: '' } })
    expect(screen.getAllByDisplayValue('0').length).toBeGreaterThanOrEqual(2)
  })

  it('日志：页面清空按钮与 StatusBar 清空回调，Diff 失败写真实错误日志', async () => {
    await renderSync()
    fireEvent.click(screen.getByRole('button', { name: /检查 Diff/ }))
    expect(await screen.findByText(/✓ diff 检查完成/)).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '清空' }))
    expect(screen.getByText('— 选择上方功能执行')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /检查 Diff/ }))
    await screen.findByText(/✓ diff 检查完成/)
    fireEvent.click(screen.getByRole('button', { name: '清空日志' }))
    expect(screen.getByText('— 选择上方功能执行')).toBeInTheDocument()

    vi.stubGlobal('fetch', vi.fn(async (input: string) => {
      if (String(input).includes('/api/sync/diff')) throw new Error('no backend')
      return { ok: true, json: async () => ({}) }
    }))
    fireEvent.click(screen.getByRole('button', { name: /检查 Diff/ }))
    expect(await screen.findByText(/⚠ diff 请求失败：no backend/)).toBeInTheDocument()
  })
})
