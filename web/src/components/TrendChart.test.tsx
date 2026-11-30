import { describe, it, expect } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import TrendChart from '@/components/TrendChart'
import type { TrendPoint } from '@/lib/types'

const data: TrendPoint[] = [
  { time: '10:00', requests: 12, avg_ttft_ms: 230, errors: 1, input_tokens: 1000, output_tokens: 200, cache_read_tokens: 300 },
  { time: '11:00', requests: 30, avg_ttft_ms: 180, errors: 0, input_tokens: 2500, output_tokens: 400, cache_read_tokens: 500 },
]

describe('TrendChart（趋势图）', () => {
  it('loading 时只渲染骨架屏', () => {
    const { container } = render(<TrendChart data={[]} loading />)
    expect(container.querySelector('.h-72.animate-pulse')).toBeInTheDocument()
    expect(screen.queryByText('趋势')).not.toBeInTheDocument()
  })

  it('默认：面积图 + 请求数指标按钮激活', () => {
    render(<TrendChart data={data} loading={false} />)
    expect(screen.getByText('趋势')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '面积' })).toHaveClass('bg-white', 'shadow')
    expect(screen.getByRole('button', { name: '柱状' })).toHaveClass('text-gray-500')
    expect(screen.getByRole('button', { name: '请求数' })).toHaveClass('bg-white', 'shadow')
    expect(screen.getByRole('button', { name: 'Tokens' })).toHaveClass('text-gray-500')
  })

  it('点击“柱状”切换到 BarChart 分支', () => {
    render(<TrendChart data={data} loading={false} />)
    fireEvent.click(screen.getByRole('button', { name: '柱状' }))
    expect(screen.getByRole('button', { name: '柱状' })).toHaveClass('bg-white', 'shadow')
    expect(screen.getByRole('button', { name: '面积' })).toHaveClass('text-gray-500')
  })

  it('点击“Tokens”切换指标分支（Object.entries metrics）', () => {
    render(<TrendChart data={data} loading={false} />)
    fireEvent.click(screen.getByRole('button', { name: 'Tokens' }))
    expect(screen.getByRole('button', { name: 'Tokens' })).toHaveClass('bg-white', 'shadow')
    expect(screen.getByRole('button', { name: '请求数' })).toHaveClass('text-gray-500')
  })

  it('柱状 + Tokens 组合切换后再切回面积 + 请求数', () => {
    render(<TrendChart data={data} loading={false} />)
    fireEvent.click(screen.getByRole('button', { name: '柱状' }))
    fireEvent.click(screen.getByRole('button', { name: 'Tokens' }))
    expect(screen.getByRole('button', { name: '柱状' })).toHaveClass('bg-white')
    expect(screen.getByRole('button', { name: 'Tokens' })).toHaveClass('bg-white')

    fireEvent.click(screen.getByRole('button', { name: '面积' }))
    fireEvent.click(screen.getByRole('button', { name: '请求数' }))
    expect(screen.getByRole('button', { name: '面积' })).toHaveClass('bg-white')
    expect(screen.getByRole('button', { name: '请求数' })).toHaveClass('bg-white')
  })

  it('空数据数组也能正常渲染（Recharts 容器存在）', () => {
    const { container } = render(<TrendChart data={[]} loading={false} />)
    expect(screen.getByText('趋势')).toBeInTheDocument()
    expect(container.querySelector('.rounded-xl.border')).toBeInTheDocument()
  })
})
