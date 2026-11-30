import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen } from '@testing-library/react'
import Models from '@/pages/Models'

describe('Models（模型健康度台，只读）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('渲染健康度标题', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    expect(await screen.findByText(/模型健康度/)).toBeInTheDocument()
  })

  it('展示模型 alias（通道来源）', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    const tavily = await screen.findAllByText('tavily/search', {}, { timeout: 3000 })
    expect(tavily.length).toBeGreaterThan(0)
    expect(screen.getAllByText('text-embedding-3-small').length).toBeGreaterThan(0)
  })

  it('展示被动健康指标（成功率/首字/请求数）', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    await screen.findAllByText('tavily/search', {}, { timeout: 3000 })
    // 聚合指标标签
    expect(screen.getAllByText(/成功率/).length).toBeGreaterThan(0)
    expect(screen.getAllByText(/首字/).length).toBeGreaterThan(0)
    expect(screen.getAllByText(/请求数/).length).toBeGreaterThan(0)
  })

  it('展示路由分流（权重命中比 %）', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    await screen.findAllByText('tavily/search', {}, { timeout: 3000 })
    // deepseek 8:2 → 80%/20%；tavily 6:4 → 60%/40%
    expect(screen.getAllByText('80%').length).toBeGreaterThan(0)
    expect(screen.getAllByText('60%').length).toBeGreaterThan(0)
  })

  it('展示熔断状态（熔断中徽标 + 原因）', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    await screen.findAllByText('tavily/search', {}, { timeout: 3000 })
    // deepseek 通道② 和 agnes 通道② 在 mock 里熔断中
    expect(screen.getAllByText(/熔断中/).length).toBeGreaterThan(0)
  })

  it('无编辑按钮（模型页纯只读）', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new Error('backend down')))
    render(<Models />)
    await screen.findAllByText('tavily/search', {}, { timeout: 3000 })
    // 不应有 添加/保存/编辑 按钮（配置全在供应商页）
    expect(screen.queryByRole('button', { name: /添加模型/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /^保存$/ })).not.toBeInTheDocument()
  })

  it('/v1/models 成功时用 API 数据渲染（零请求 / 零权重 / 缺省 kind 分支）', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({
        data: [{
          id: 'api-m1',
          alias: 'zero-alias',
          // kind 缺省 → KIND_LABEL[m.kind || 'chat'] → '对话'
          routes: [{
            id: 'api-r1',
            provider_name: 'api-provider',
            channel_name: 'api-channel',
            real_name: 'zero-real',
            weight: 0, // totalW === 0 → 命中比 0%
            // requests === 0 → modelHealth 走 zero 分支
            health: { requests: 0, success_rate: 0, avg_ttft_ms: 0, error_count: 0 },
          }],
        }],
      }),
    })
    vi.stubGlobal('fetch', fetchMock)
    render(<Models />)

    expect(await screen.findByText('zero-alias')).toBeInTheDocument()
    expect(fetchMock).toHaveBeenCalledWith('/v1/models')
    // modelHealth 零请求兜底：健康 / 100% / 0ms / 0 次（summary 卡片也有“健康”，用 getAllByText）
    expect(screen.getAllByText('健康').length).toBeGreaterThan(0)
    expect(screen.getByText('100.0%')).toBeInTheDocument()
    expect(screen.getByText('0ms')).toBeInTheDocument()
    // hitRatio 零权重兜底 → 0%
    expect(screen.getByText('0%')).toBeInTheDocument()
    // 缺省 kind 回退到 chat
    expect(screen.getByText('对话')).toBeInTheDocument()
  })

  it('/v1/models 返回空 data 时回退内置默认模型', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
      ok: true,
      json: async () => ({ data: [] }),
    }))
    render(<Models />)
    const aliases = await screen.findAllByText('deepseek-v4-flash', {}, { timeout: 3000 })
    expect(aliases.length).toBeGreaterThan(0)
    expect(screen.getAllByText(/熔断中/).length).toBeGreaterThan(0)
  })
})
