import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import Heatmap from '@/components/Heatmap'

// 固定“今天”为 2025-06-18（周三），使 53 周窗口、未来格与月份标签可确定断言
const NOW = new Date(2025, 5, 18, 12, 0, 0)
const WEEKDAY = (NOW.getDay() + 6) % 7 // 周一=0，周三=2
const TODAY_INDEX = 52 * 7 + WEEKDAY

function localKey(d: Date): string {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}

function daysAgo(n: number): Date {
  const d = new Date(NOW)
  d.setDate(d.getDate() - n)
  return d
}

function cellIndex(nDaysAgo: number): number {
  return TODAY_INDEX - nDaysAgo
}

describe('Heatmap（使用热力图）', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.setSystemTime(NOW)
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('loading 时只渲染骨架屏', () => {
    const { container } = render(<Heatmap data={[]} loading />)
    expect(container.querySelector('.h-32.animate-pulse')).toBeInTheDocument()
    expect(screen.queryByText('使用热力图')).not.toBeInTheDocument()
    expect(container.querySelectorAll('.aspect-square')).toHaveLength(0)
  })

  it('空数据：渲染 53×7 格子、标题、图例与 0 汇总', () => {
    const { container } = render(<Heatmap data={[]} />)
    expect(screen.getByText('使用热力图')).toBeInTheDocument()
    expect(screen.getByText(/过去 53 周/)).toBeInTheDocument()
    expect(screen.getByText(/0 Tokens · 0 次请求/)).toBeInTheDocument()
    const cells = container.querySelectorAll('.aspect-square')
    expect(cells).toHaveLength(371)
    for (let i = 0; i < cells.length; i++) {
      // 今天之后的格子是 future，只渲染 opacity-0，不带颜色类
      if (i > TODAY_INDEX) {
        expect(cells[i]).toHaveClass('opacity-0')
        expect(cells[i]).not.toHaveClass('bg-gray-100')
      } else {
        expect(cells[i]).toHaveClass('bg-gray-100') // levelOf(0) === 0
      }
    }
    // 图例 5 档
    expect(container.querySelectorAll('.h-3.w-3.rounded-sm')).toHaveLength(5)
    // 月份标签（首周必显示 + 跨月切换）
    const monthLabels = container.querySelector('.pl-8')!
    expect(Array.from(monthLabels.children).filter(c => c.textContent?.includes('月')).length).toBeGreaterThanOrEqual(2)
  })

  it('按非零天四分位分档：1~5 次分别落到 level 1/1/2/3/4（阈值为 v2/v3/v4）', () => {
    // 5 个非零值 [1..5] -> thresholds = [2, 3, 4]；levelOf 使用 <=，故 1、2 同为 level 1
    const values = [350, 300, 250, 200, 150]
    const counts = [1, 2, 3, 4, 5]
    const data = values.map((ago, i) => ({ date: localKey(daysAgo(ago)), requests: counts[i], tokens: 100 }))
    const { container } = render(<Heatmap data={data} />)
    const cells = container.querySelectorAll('.aspect-square')
    const expectedColors = ['bg-green-100', 'bg-green-100', 'bg-green-300', 'bg-green-500', 'bg-green-700']
    values.forEach((ago, i) => {
      expect(cells[cellIndex(ago)]).toHaveClass(expectedColors[i])
    })
    expect(screen.getByText(/500 Tokens · 15 次请求/)).toBeInTheDocument()
  })

  it('全零数据时阈值退化为 Infinity，所有格子仍为最浅色', () => {
    const { container } = render(<Heatmap data={[{ date: localKey(NOW), requests: 0, tokens: 0 }]} />)
    const cells = container.querySelectorAll('.aspect-square')
    expect(cells[TODAY_INDEX]).toHaveClass('bg-gray-100')
  })

  it('悬停过去某天显示 prompt（日期 + 请求数 + tokens），移出后消失', () => {
    const ago = 5
    const date = daysAgo(ago)
    const { container } = render(<Heatmap data={[{ date: localKey(date), requests: 42, tokens: 12345 }]} />)
    const cells = container.querySelectorAll('.aspect-square')
    const cell = cells[cellIndex(ago)]

    fireEvent.mouseEnter(cell)
    const tip = container.querySelector('.pointer-events-none.absolute.z-20') as HTMLElement
    expect(tip).toBeInTheDocument()
    expect(tip).toHaveTextContent('42 次请求 · 12,345 Tokens')
    expect(tip).toHaveTextContent(
      date.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric', weekday: 'short' })
    )

    fireEvent.mouseLeave(cell)
    expect(container.querySelector('.z-20')).not.toBeInTheDocument()
  })

  it('未来日期的格子透明、数据不计入总量、悬停不显示 prompt', () => {
    const future = daysAgo(-1) // 明天
    const { container } = render(<Heatmap data={[{ date: localKey(future), requests: 999, tokens: 9999 }]} />)
    expect(screen.getByText(/0 Tokens · 0 次请求/)).toBeInTheDocument()
    const cells = container.querySelectorAll('.aspect-square')
    const futureIndex = TODAY_INDEX + 1
    expect(cells[futureIndex]).toHaveClass('opacity-0')
    expect(cells[futureIndex]).not.toHaveClass('bg-gray-100')
    fireEvent.mouseEnter(cells[futureIndex])
    expect(container.querySelector('.z-20')).not.toBeInTheDocument()
  })

  it('同一天多条数据按 Map 最后一条覆盖', () => {
    const date = localKey(daysAgo(7))
    const { container } = render(<Heatmap data={[
      { date, requests: 1, tokens: 1 },
      { date, requests: 77, tokens: 888 },
    ]} />)
    expect(screen.getByText(/888 Tokens · 77 次请求/)).toBeInTheDocument()
    const cells = container.querySelectorAll('.aspect-square')
    fireEvent.mouseEnter(cells[cellIndex(7)])
    const tip = container.querySelector('.z-20') as HTMLElement
    expect(tip).toHaveTextContent('77 次请求 · 888 Tokens')
  })
})
