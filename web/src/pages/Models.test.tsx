import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen } from '@testing-library/react'
import Models from '@/pages/Models'

// 真实 /v1/models 的形状：只有 id / object / owned_by，没有被动健康数据
const REAL_MODELS = {
  data: [
    { id: 'mock-model', object: 'model', owned_by: 'mock-provider' },
    { id: 'gpt-mock', object: 'model', owned_by: 'mock-provider' },
  ],
}

function stubFetch(json: unknown) {
  const fetchMock = vi.fn().mockResolvedValue({ ok: true, json: async () => json })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

describe('Models（模型健康度台，只读 / 不造假数据）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('渲染健康度标题，并按真实模型数量计数', async () => {
    stubFetch(REAL_MODELS)
    render(<Models />)

    expect(await screen.findByText('模型健康度（2）')).toBeInTheDocument()
    expect(screen.getByText(/被动统计真实请求/)).toBeInTheDocument()
  })

  it('/v1/models 成功路径：用 API 返回的真实 id 作为 alias 渲染', async () => {
    const fetchMock = stubFetch(REAL_MODELS)
    render(<Models />)

    expect(await screen.findByText('mock-model')).toBeInTheDocument()
    expect(screen.getByText('gpt-mock')).toBeInTheDocument()
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(fetchMock).toHaveBeenCalledWith('/v1/models')
    // 不再编造旧的假模型名
    expect(screen.queryByText(/tavily\/search/)).not.toBeInTheDocument()
    expect(screen.queryByText(/deepseek-v4-flash/)).not.toBeInTheDocument()
  })

  it('真实模型是空健康：0 请求 / 100.0% / 0ms、无熔断、无伪造通道来源', async () => {
    stubFetch(REAL_MODELS)
    render(<Models />)

    await screen.findByText('mock-model')

    // 聚合指标标签仍在，但值是诚实的空统计（不是旧的 80% / 60% 假数据）
    expect(screen.getAllByText('成功率')).toHaveLength(2)
    expect(screen.getAllByText('首字')).toHaveLength(2)
    expect(screen.getAllByText('请求数')).toHaveLength(2)
    expect(screen.getAllByText('100.0%')).toHaveLength(2)
    expect(screen.getAllByText('0ms')).toHaveLength(2)
    screen.getAllByText('请求数').forEach(label => {
      expect(label.nextElementSibling).toHaveTextContent('0')
    })
    // routes: [] → 没有通道行，因此 owned_by 不会被伪装成通道来源
    expect(screen.queryByText(/mock-provider/)).not.toBeInTheDocument()
    // 没有整数百分比的路由命中比行（100.0% 是空健康的成功率兜底，不是命中比）
    expect(screen.queryAllByText(/^\d+%$/)).toHaveLength(0)
    expect(screen.queryByText(/熔断中/)).not.toBeInTheDocument()
    // 总体状态：空健康按 healthy 计，降级/异常为 0
    expect(screen.getByText('模型总数').parentElement).toHaveTextContent('模型总数2')
    expect(screen.getAllByText('健康').length).toBeGreaterThan(0)
    expect(screen.getByText('降级').parentElement).toHaveTextContent('降级0')
    expect(screen.getByText('异常').parentElement).toHaveTextContent('异常0')
  })

  it('纯只读：整页没有任何编辑按钮', async () => {
    stubFetch(REAL_MODELS)
    render(<Models />)

    await screen.findByText('mock-model')

    expect(screen.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /添加模型|保存|编辑/ })).not.toBeInTheDocument()
  })

  it('/v1/models 响应缺 data 字段时兜底为空态（不崩溃、不造假模型）', async () => {
    stubFetch({})
    render(<Models />)

    expect(await screen.findByText('模型健康度（0）')).toBeInTheDocument()
    expect(screen.getByText('模型总数').parentElement).toHaveTextContent('模型总数0')
    expect(screen.queryByText(/熔断中/)).not.toBeInTheDocument()
  })

  it('缺省字段兜底：条目缺 id/owned_by 时用空 alias、kind 回退对话，不渲染 undefined', async () => {
    // 真实 API 每项只有 id/object/owned_by；这里故意缺 id，验证 m.id || '' 兜底
    stubFetch({ data: [{ object: 'model' }, { id: 'gpt-mock' }] })
    const { container } = render(<Models />)

    expect(await screen.findByText('模型健康度（2）')).toBeInTheDocument()
    expect(screen.getAllByText('对话')).toHaveLength(2)
    expect(screen.getByText('gpt-mock')).toBeInTheDocument()
    expect(container.textContent).not.toContain('undefined')
    expect(screen.queryByText(/熔断中/)).not.toBeInTheDocument()
  })

  it('fetch reject → 空态，不显示任何假模型或假健康指标', async () => {
    const fetchMock = vi.fn().mockRejectedValue(new Error('backend down'))
    vi.stubGlobal('fetch', fetchMock)
    render(<Models />)

    expect(await screen.findByText('模型健康度（0）')).toBeInTheDocument()
    expect(screen.getByText('模型总数').parentElement).toHaveTextContent('模型总数0')
    expect(fetchMock).toHaveBeenCalledWith('/v1/models')
    // 旧的 DEFAULT_MODELS 假数据已删除：失败时不能出现假模型、假成功率、熔断徽标
    expect(screen.queryByText(/tavily\/search|deepseek-v4-flash|text-embedding-3-small/)).not.toBeInTheDocument()
    expect(screen.queryByText('80%')).not.toBeInTheDocument()
    expect(screen.queryByText('60%')).not.toBeInTheDocument()
    expect(screen.queryByText(/熔断中/)).not.toBeInTheDocument()
  })

  it('/v1/models 返回空 data 数组时保持空态（不再回退内置默认模型）', async () => {
    stubFetch({ data: [] })
    render(<Models />)

    expect(await screen.findByText('模型健康度（0）')).toBeInTheDocument()
    expect(screen.getByText('模型总数').parentElement).toHaveTextContent('模型总数0')
    expect(screen.queryByText(/tavily\/search|deepseek-v4-flash/)).not.toBeInTheDocument()
    expect(screen.queryByText(/熔断中/)).not.toBeInTheDocument()
  })
})
