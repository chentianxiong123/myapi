import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import Mcp from '@/pages/Mcp'
import Toast from '@/components/Toast'

function jsonRes(data: unknown, init: { ok?: boolean; status?: number; statusText?: string } = {}) {
  return {
    ok: init.ok ?? true,
    status: init.status ?? 200,
    statusText: init.statusText ?? 'OK',
    json: async () => data,
  }
}

// 这些只是 mock API 的返回值，页面唯一数据来源是 GET /api/mcp
const apiTools = [
  { tool: 'search', enabled: true, models: ['tavily/search', 'exa/search'], max_results: 5, search_type: 'web' },
  { tool: 'vision', enabled: true, models: ['gemini-3.5-flash-lite', 'sensenova-6.8-flash'], max_results: 0, search_type: '' },
]
const apiServers = [
  { id: 'mcp-1', name: 'myapi-search', command: 'myapi', args: '--mcp search', env: { MYAPI_KEY: 'sk-myapi-master' }, transport: 'stdio', url: '', enabled: true },
  { id: 'mcp-2', name: 'myapi-vision', command: 'myapi', args: '--mcp vision', env: {}, transport: 'stdio', url: '', enabled: false },
]

interface StubOpts {
  rejectGet?: boolean
  rejectPut?: boolean
  getData?: unknown
  putData?: unknown
}

/** 按方法与 URL 分发 mock fetch：GET /api/mcp 读配置，PUT /api/mcp 保存 */
function stubFetch(opts: StubOpts = {}) {
  const fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    const url = String(input)
    if (url.startsWith('/api/mcp')) {
      if (init?.method === 'PUT') {
        if (opts.rejectPut) throw new Error('backend down')
        return jsonRes(opts.putData ?? { ok: true })
      }
      if (opts.rejectGet) throw new Error('GET unavailable')
      return jsonRes(opts.getData ?? { tools: apiTools, servers: apiServers })
    }
    return jsonRes({}, { ok: false, status: 404, statusText: 'Not Found' })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

async function renderLoaded(opts: StubOpts = {}) {
  const fetchMock = stubFetch(opts)
  render(<><Mcp /><Toast /></>)
  await screen.findByDisplayValue('myapi-search')
  return fetchMock
}

describe('Mcp 页（MCP 工具映射 / Server 配置）', () => {
  beforeEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals() })

  it('加载时 GET /api/mcp，并按真实返回渲染工具/Server/概览（不再断言无 GET）', async () => {
    const fetchMock = stubFetch()
    render(<Mcp />)
    expect(screen.getByText('MCP 接口')).toBeInTheDocument()

    expect(await screen.findByDisplayValue('myapi-search')).toBeInTheDocument()
    expect(screen.getByText('工具映射（模型 → MCP 工具）')).toBeInTheDocument()
    expect(screen.getByText('搜索（webSearch）')).toBeInTheDocument()
    expect(screen.getByText('识图（vision）')).toBeInTheDocument()
    expect(screen.getByDisplayValue('tavily/search, exa/search')).toBeInTheDocument()
    expect(screen.getByDisplayValue('gemini-3.5-flash-lite, sensenova-6.8-flash')).toBeInTheDocument()
    expect(screen.getByText('MCP Server（agent 的 mcpServers 配置）')).toBeInTheDocument()
    expect(screen.getByDisplayValue('myapi-vision')).toBeInTheDocument()
    expect(screen.getByDisplayValue('--mcp search')).toBeInTheDocument()
    expect(screen.getByText('2/2')).toBeInTheDocument()

    expect(fetchMock.mock.calls.some((c: any[]) =>
      String(c[0]).startsWith('/api/mcp') && !c[1]?.method)).toBe(true)
  })

  it('GET 返回空数组时显示真实空态，不塞示例工具/Server', async () => {
    stubFetch({ getData: { tools: [], servers: [] } })
    render(<Mcp />)

    expect(await screen.findByText('暂无 MCP 工具配置（数据来自 /api/mcp）')).toBeInTheDocument()
    expect(screen.getByText('暂无 MCP Server 配置（数据来自 /api/mcp）')).toBeInTheDocument()
    expect(screen.getByText('0/0')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('myapi-search')).not.toBeInTheDocument()
    expect(screen.queryByText('搜索（webSearch）')).not.toBeInTheDocument()
  })

  it('GET 抛错时保持空态，不造假数据', async () => {
    stubFetch({ rejectGet: true })
    render(<Mcp />)

    expect(await screen.findByText('暂无 MCP 工具配置（数据来自 /api/mcp）')).toBeInTheDocument()
    expect(screen.getByText('暂无 MCP Server 配置（数据来自 /api/mcp）')).toBeInTheDocument()
    expect(screen.queryByDisplayValue('myapi-search')).not.toBeInTheDocument()
  })

  it('GET 返回缺字段时按空数组兜底', async () => {
    stubFetch({ getData: { ok: true } })
    render(<Mcp />)

    expect(await screen.findByText('暂无 MCP 工具配置（数据来自 /api/mcp）')).toBeInTheDocument()
    expect(screen.getByText('暂无 MCP Server 配置（数据来自 /api/mcp）')).toBeInTheDocument()
  })

  it('工具启用开关与参数编辑（最大结果数 / 搜索类型）', async () => {
    await renderLoaded()
    const checkboxes = screen.getAllByRole('checkbox') as HTMLInputElement[]
    expect(checkboxes).toHaveLength(4) // 2 工具 + 2 Server
    expect(checkboxes[0].checked).toBe(true)
    fireEvent.click(checkboxes[0])
    expect(checkboxes[0].checked).toBe(false)
    expect(screen.getByText('1/2')).toBeInTheDocument()

    fireEvent.change(screen.getByDisplayValue('5'), { target: { value: '10' } })
    expect(screen.getByDisplayValue('10')).toBeInTheDocument()
    fireEvent.change(screen.getAllByRole('combobox')[0], { target: { value: 'news' } })
    expect((screen.getAllByRole('combobox')[0] as HTMLSelectElement).value).toBe('news')
  })

  it('保存按钮 PUT /api/mcp，提交 GET 到的真实数据并提示成功', async () => {
    const fetchMock = await renderLoaded()
    fireEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => {
      expect(fetchMock.mock.calls.some((c: any[]) =>
        String(c[0]).startsWith('/api/mcp') && c[1]?.method === 'PUT')).toBe(true)
    })
    const call = fetchMock.mock.calls.find((c: any[]) =>
      String(c[0]).startsWith('/api/mcp') && c[1]?.method === 'PUT')!
    const body = JSON.parse(String(call[1]?.body ?? ''))
    expect(body.tools.map((t: any) => t.tool)).toEqual(['search', 'vision'])
    expect(body.tools[0].models).toEqual(['tavily/search', 'exa/search'])
    expect(body.servers[0].name).toBe('myapi-search')
    expect(body.servers[1].enabled).toBe(false)
    expect(await screen.findByText('MCP 配置已保存')).toBeInTheDocument()
  })

  it('保存 PUT 抛错时展示真实错误，已加载数据仍在', async () => {
    await renderLoaded({ rejectPut: true })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('backend down')).toBeInTheDocument()
    expect(screen.queryByText('后端未实现，仅本地保存')).not.toBeInTheDocument()
    expect(screen.getByDisplayValue('myapi-search')).toBeInTheDocument()
    expect(screen.getByDisplayValue('myapi-vision')).toBeInTheDocument()
  })

  it('保存返回 ok:false 时展示后端 error，不谎报成功', async () => {
    await renderLoaded({ putData: { ok: false, error: '写入网关配置失败' } })
    fireEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('写入网关配置失败')).toBeInTheDocument()
    expect(screen.queryByText('MCP 配置已保存')).not.toBeInTheDocument()
  })

  it('添加 / 删除 Server，切换 transport 后出现端点 URL 输入', async () => {
    await renderLoaded()
    const nameInputs = () => screen.getAllByPlaceholderText('server 名（如 myapi-search）')
    expect(nameInputs()).toHaveLength(2)

    fireEvent.click(screen.getByRole('button', { name: /添加 Server/ }))
    expect(nameInputs()).toHaveLength(3)

    const delButtons = document.querySelectorAll('button.text-red-500')
    expect(delButtons).toHaveLength(3)
    fireEvent.click(delButtons[0])
    expect(nameInputs()).toHaveLength(2)

    fireEvent.change(screen.getAllByRole('combobox')[1], { target: { value: 'http' } })
    expect((screen.getAllByRole('combobox')[1] as HTMLSelectElement).value).toBe('http')
    expect(screen.getByPlaceholderText('http://myapi:3000/mcp')).toBeInTheDocument()
  })

  it('工具绑定模型可改、结果数清空回退 5、识图关闭后概览显示关', async () => {
    await renderLoaded()
    fireEvent.change(screen.getByPlaceholderText('tavily/search, exa/search'), {
      target: { value: 'google/search, bing/search' },
    })
    expect(screen.getByDisplayValue('google/search, bing/search')).toBeInTheDocument()

    const maxResults = screen.getByRole('spinbutton') as HTMLInputElement
    fireEvent.change(maxResults, { target: { value: '10' } })
    expect((screen.getByRole('spinbutton') as HTMLInputElement).value).toBe('10')
    fireEvent.change(screen.getByRole('spinbutton'), { target: { value: '' } })
    expect((screen.getByRole('spinbutton') as HTMLInputElement).value).toBe('5')

    const checkboxes = screen.getAllByRole('checkbox') as HTMLInputElement[]
    expect(checkboxes[1].checked).toBe(true)
    fireEvent.click(checkboxes[1])
    expect(checkboxes[1].checked).toBe(false)
    expect(screen.getByText('识图').closest('div.rounded-xl')).toHaveTextContent('关')
    expect(screen.getByText('1/2')).toBeInTheDocument()
  })

  it('Server 表单各字段可编辑，启用开关双向切换，sse 端点可填', async () => {
    await renderLoaded()
    fireEvent.change(screen.getAllByPlaceholderText('server 名（如 myapi-search）')[0], {
      target: { value: 'renamed-search' },
    })
    expect(screen.getByDisplayValue('renamed-search')).toBeInTheDocument()
    fireEvent.change(screen.getAllByPlaceholderText('myapi')[0], { target: { value: 'npx' } })
    expect(screen.getByDisplayValue('npx')).toBeInTheDocument()
    fireEvent.change(screen.getAllByPlaceholderText('--mcp search')[0], { target: { value: '--mcp search --debug' } })
    expect(screen.getByDisplayValue('--mcp search --debug')).toBeInTheDocument()

    const serverCheckbox = screen.getAllByRole('checkbox')[2] as HTMLInputElement
    expect(serverCheckbox.checked).toBe(true)
    fireEvent.click(serverCheckbox)
    expect(serverCheckbox.checked).toBe(false)
    expect(screen.getByText('MCP Server').closest('div.rounded-xl')).toHaveTextContent('0')
    fireEvent.click(serverCheckbox)
    expect(serverCheckbox.checked).toBe(true)
    expect(screen.getByText('MCP Server').closest('div.rounded-xl')).toHaveTextContent('1')

    fireEvent.change(screen.getAllByRole('combobox')[1], { target: { value: 'sse' } })
    fireEvent.change(screen.getByPlaceholderText('http://myapi:3000/mcp'), {
      target: { value: 'http://localhost:3000/sse' },
    })
    expect(screen.getByDisplayValue('http://localhost:3000/sse')).toBeInTheDocument()
  })
})
