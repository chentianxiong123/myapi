import { describe, it, expect } from 'vitest'
import { render, screen } from '@testing-library/react'
import { createRef } from 'react'
import { Card, CardHeader, CardTitle, CardContent } from '@/components/ui/card'

describe('Card（UI 原子组件）', () => {
  it('Card 渲染带基础样式的 div 并支持子元素与属性透传', () => {
    const ref = createRef<HTMLDivElement>()
    render(<Card ref={ref} data-testid="card" title="卡片标题"><span>卡片内容</span></Card>)
    const card = screen.getByTestId('card')
    expect(card.tagName).toBe('DIV')
    expect(card).toHaveClass('rounded-xl', 'border', 'bg-white', 'dark:bg-gray-800')
    expect(card).toHaveAttribute('title', '卡片标题')
    expect(card).toHaveTextContent('卡片内容')
    expect(ref.current).toBe(card)
  })

  it('Card 自定义 className 通过 cn 合并', () => {
    render(<Card className="shadow-lg p-4" data-testid="card2" />)
    expect(screen.getByTestId('card2')).toHaveClass('shadow-lg', 'p-4', 'rounded-xl')
  })

  it('CardHeader 渲染基础样式并透传 props/ref', () => {
    const ref = createRef<HTMLDivElement>()
    render(<CardHeader ref={ref} data-testid="header" id="h1"><span>头部</span></CardHeader>)
    const header = screen.getByTestId('header')
    expect(header).toHaveClass('flex', 'flex-col', 'space-y-1.5', 'p-6')
    expect(header).toHaveAttribute('id', 'h1')
    expect(header).toHaveTextContent('头部')
    expect(ref.current).toBe(header)
  })

  it('CardHeader 自定义 className 覆盖默认 padding', () => {
    render(<CardHeader className="p-2" data-testid="header2" />)
    const header = screen.getByTestId('header2')
    expect(header).toHaveClass('p-2')
    expect(header).not.toHaveClass('p-6')
  })

  it('CardTitle 渲染 h3 标签、基础样式并透传 props/ref', () => {
    const ref = createRef<HTMLHeadingElement>()
    render(<CardTitle ref={ref} data-testid="title">标题文本</CardTitle>)
    const title = screen.getByTestId('title')
    expect(title.tagName).toBe('H3')
    expect(title).toHaveClass('font-semibold', 'leading-none', 'tracking-tight')
    expect(title).toHaveTextContent('标题文本')
    expect(ref.current).toBe(title)
  })

  it('CardTitle 自定义 className 合并', () => {
    render(<CardTitle className="text-xl" data-testid="title2">大标题</CardTitle>)
    expect(screen.getByTestId('title2')).toHaveClass('text-xl', 'font-semibold')
  })

  it('CardContent 渲染基础样式并透传 props/ref', () => {
    const ref = createRef<HTMLDivElement>()
    render(<CardContent ref={ref} data-testid="content"><p>正文</p></CardContent>)
    const content = screen.getByTestId('content')
    expect(content).toHaveClass('p-6', 'pt-0')
    expect(content).toHaveTextContent('正文')
    expect(ref.current).toBe(content)
  })

  it('CardContent 自定义 className 覆盖默认 padding', () => {
    render(<CardContent className="p-2" data-testid="content2" />)
    expect(screen.getByTestId('content2')).toHaveClass('p-2')
    expect(screen.getByTestId('content2')).not.toHaveClass('p-6')
  })

  it('组合使用 Card 各子组件', () => {
    render(
      <Card data-testid="combo">
        <CardHeader>
          <CardTitle>组合标题</CardTitle>
        </CardHeader>
        <CardContent>组合内容</CardContent>
      </Card>
    )
    const card = screen.getByTestId('combo')
    expect(card.querySelector('h3')).toHaveTextContent('组合标题')
    expect(card).toHaveTextContent('组合内容')
  })

  it('各子组件 displayName 正确', () => {
    expect(Card.displayName).toBe('Card')
    expect(CardHeader.displayName).toBe('CardHeader')
    expect(CardTitle.displayName).toBe('CardTitle')
    expect(CardContent.displayName).toBe('CardContent')
  })
})
