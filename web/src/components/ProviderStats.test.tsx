import { describe, it, expect } from 'vitest'
import { render, screen } from '@testing-library/react'
import ProviderStats from '@/components/ProviderStats'
import type { ProviderStat } from '@/lib/types'

/** 字段严格对应 ProviderStat，statusIcon 的四档（含 default）各造一条 */
function provider(overrides: Partial<ProviderStat> = {}): ProviderStat {
  return {
    name: 'default-provider',
    base_url: 'https://example.com/v1',
    status: 'healthy',
    total_requests: 100,
    avg_ttft_ms: 100,
    error_rate: 0,
    weight: 1,
    total_input_tokens: 0,
    total_output_tokens: 0,
    total_cache_read_tokens: 0,
    total_cache_creation_tokens: 0,
    cache_hit_rate: 0,
    ...overrides,
  }
}

const PROVIDERS: ProviderStat[] = [
  provider({ name: 'deepseek', status: 'healthy', total_requests: 1234, avg_ttft_ms: 180.6, error_rate: 0.125, weight: 8 }),
  provider({ name: 'sensenova', status: 'cooldown', total_requests: 500, avg_ttft_ms: 240, error_rate: 0.5, weight: 2 }),
  provider({ name: 'tavily', status: 'error', total_requests: 12, avg_ttft_ms: 99, error_rate: 1, weight: 1 }),
  // 未知状态走 statusIcon 的 default 分支（真组件对后端新增状态应降级显示）
  provider({ name: 'maintenance-one', status: 'maintenance' as any, total_requests: 0, avg_ttft_ms: 0, error_rate: 0, weight: 0 }),
]

describe('ProviderStats（供应商状态表）', () => {
  it('loading=true 时只渲染骨架，不渲染标题与表格', () => {
    const { container } = render(<ProviderStats providers={PROVIDERS} loading />)
    expect(container.querySelector('.animate-pulse')).toBeInTheDocument()
    expect(screen.queryByText('Provider 状态')).not.toBeInTheDocument()
    expect(screen.queryByRole('table')).not.toBeInTheDocument()
  })

  it('loading=false 时渲染表头与格式化后的数据行', () => {
    const { container } = render(<ProviderStats providers={PROVIDERS} loading={false} />)
    expect(screen.getByText('Provider 状态')).toBeInTheDocument()
    ;['Provider', '请求数', '平均 TTFT', '错误率', '权重', '状态'].forEach(header =>
      expect(screen.getByRole('columnheader', { name: header })).toBeInTheDocument())

    expect(screen.getByText('deepseek')).toBeInTheDocument()
    expect(screen.getByText('1,234')).toBeInTheDocument()   // total_requests.toLocaleString()
    expect(screen.getByText('181ms')).toBeInTheDocument()   // 180.6.toFixed(0)
    expect(screen.getByText('12.5%')).toBeInTheDocument()   // (0.125 * 100).toFixed(1)
    expect(screen.getByText('8')).toBeInTheDocument()
    expect(container.querySelectorAll('tbody tr')).toHaveLength(4)
  })

  it('statusIcon 覆盖 healthy / cooldown / error / 未知四档图标与文案', () => {
    const { container } = render(<ProviderStats providers={PROVIDERS} loading={false} />)
    expect(container.querySelector('svg.text-green-500')).toBeInTheDocument()
    expect(container.querySelector('svg.text-yellow-500')).toBeInTheDocument()
    expect(container.querySelector('svg.text-red-500')).toBeInTheDocument()
    expect(container.querySelector('svg.text-gray-400')).toBeInTheDocument()

    expect(screen.getByText('healthy')).toBeInTheDocument()
    expect(screen.getByText('cooldown')).toBeInTheDocument()
    expect(screen.getByText('error')).toBeInTheDocument()
    expect(screen.getByText('maintenance')).toBeInTheDocument()
  })

  it('providers 为空数组时渲染空表格且无数据行', () => {
    const { container } = render(<ProviderStats providers={[]} loading={false} />)
    expect(screen.getByRole('table')).toBeInTheDocument()
    expect(container.querySelectorAll('tbody tr')).toHaveLength(0)
  })
})
