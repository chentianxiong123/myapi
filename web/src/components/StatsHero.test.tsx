import { describe, it, expect } from 'vitest'
import { render, screen } from '@testing-library/react'
import StatsHero from '@/components/StatsHero'
import type { StatsSummary } from '@/lib/types'

const stats: StatsSummary = {
  total_requests: 1234,
  success_count: 1204,
  success_rate: 97.6,
  error_count: 29,
  error_rate: 2.4,
  total_input_tokens: 355000,
  total_output_tokens: 101000,
  total_cache_creation_tokens: 123000,
  total_cache_read_tokens: 890000,
  real_total_tokens: 456000,
  cache_hit_rate: 39.4,
  avg_ttft_ms: 245,
  avg_latency_ms: 1800,
  avg_speed_tps: 45,
  active_providers: 3,
  total_providers: 3,
}

describe('StatsHero（统计概览）', () => {
  it('渲染统计卡（总 Tokens 替代总成本）', () => {
    render(<StatsHero stats={stats} loading={false} />)
    expect(screen.getByText('请求数')).toBeInTheDocument()
    expect(screen.getByText('总 Tokens')).toBeInTheDocument()
    expect(screen.getByText(/成功/)).toBeInTheDocument()
    // 后端 success_rate 已是百分点（97.6 = 97.6%），不再乘 100
    expect(screen.getByText(/成功 97\.6%/)).toBeInTheDocument()
    expect(screen.getByText(/2\.4%/)).toBeInTheDocument()
  })

  it('不渲染成本（cost 已彻底删除）', () => {
    render(<StatsHero stats={stats} loading={false} />)
    expect(screen.queryByText(/成本|费用|cost/i)).not.toBeInTheDocument()
  })

  it('loading 时显示骨架', () => {
    render(<StatsHero stats={null as any} loading={true} />)
    expect(document.querySelector('.animate-pulse')).toBeInTheDocument()
  })

  // 按中文 label 定位所在卡片，避免多个卡片数值相同造成歧义
  function cardOf(label: string): HTMLElement {
    return screen.getByText(label).closest('.rounded-xl') as HTMLElement
  }

  it('stats=null 且 loading=false 时也显示骨架（!stats 分支）', () => {
    const { container } = render(<StatsHero stats={null} loading={false} />)
    expect(container.querySelectorAll('.animate-pulse')).toHaveLength(8)
    expect(screen.queryByText('请求数')).not.toBeInTheDocument()
  })

  it('渲染全部 8 张卡与 8 个 lucide 图标', () => {
    const { container } = render(<StatsHero stats={stats} loading={false} />)
    const labels = ['请求数', '总 Tokens', '输入 Tokens', '输出 Tokens', '缓存读取', '缓存写入', '平均首字', '错误率']
    labels.forEach(label => expect(screen.getByText(label)).toBeInTheDocument())
    expect(container.querySelectorAll('.rounded-xl.border')).toHaveLength(8)
    expect(container.querySelectorAll('svg')).toHaveLength(8)
  })

  it('formatTokens 三档边界：M / k / 原始数字，百分比按后端百分点直接显示', () => {
    const boundary: StatsSummary = {
      ...stats,
      total_requests: 1_234_567,
      total_input_tokens: 2_500_000,
      total_output_tokens: 355_000,
      total_cache_creation_tokens: 999,
      total_cache_read_tokens: 500_000,
      success_rate: 97.6,
      cache_hit_rate: 39.4,
      error_rate: 2.4,
      avg_ttft_ms: 245.7,
      avg_speed_tps: 45.6,
    }
    render(<StatsHero stats={boundary} loading={false} />)
    expect(cardOf('请求数')).toHaveTextContent('1,234,567')
    expect(cardOf('请求数')).toHaveTextContent('成功 97.6%')
    expect(cardOf('输入 Tokens')).toHaveTextContent('2.5M')
    expect(cardOf('输入 Tokens')).toHaveTextContent('新鲜 2.0M')
    expect(cardOf('输出 Tokens')).toHaveTextContent('355.0k')
    expect(cardOf('输出 Tokens')).toHaveTextContent('均速 45.6 tok/s')
    expect(cardOf('缓存读取')).toHaveTextContent('500.0k')
    expect(cardOf('缓存读取')).toHaveTextContent('命中率 39.4%')
    expect(cardOf('缓存写入')).toHaveTextContent('999')
    expect(cardOf('平均首字')).toHaveTextContent('246ms')
    expect(cardOf('错误率')).toHaveTextContent('2.4%')
    expect(cardOf('错误率')).toHaveTextContent('29 次')
  })

  it('小于 1000 的 token 值走 toLocaleString 分支', () => {
    const small: StatsSummary = {
      ...stats,
      total_input_tokens: 999,
      total_cache_read_tokens: 0,
      total_output_tokens: 12,
      total_cache_creation_tokens: 0,
    }
    render(<StatsHero stats={small} loading={false} />)
    expect(cardOf('输入 Tokens')).toHaveTextContent('新鲜 999')
    expect(cardOf('输出 Tokens')).toHaveTextContent('12')
    expect(cardOf('缓存写入')).toHaveTextContent('0')
  })
})
