import { describe, it, expect, vi } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import { createRef } from 'react'
import { Button } from '@/components/ui/button'

describe('Button（UI 原子组件）', () => {
  it('默认渲染：default variant + default size + 基础样式', () => {
    render(<Button>保存</Button>)
    const btn = screen.getByRole('button', { name: '保存' })
    expect(btn).toBeInTheDocument()
    expect(btn.tagName).toBe('BUTTON')
    expect(btn).toHaveClass(
      'inline-flex', 'rounded-md', 'text-sm', 'font-medium',
      'bg-teal-blue', 'text-white', 'hover:bg-teal-blue',
      'h-9', 'px-4', 'py-2'
    )
  })

  it.each([
    ['destructive', 'bg-red-600', 'hover:bg-red-700'],
    ['outline', 'border', 'hover:bg-gray-50'],
    ['ghost', 'hover:bg-gray-100', 'dark:hover:bg-gray-700'],
    ['link', 'underline-offset-4', 'hover:underline'],
  ] as const)('variant=%s 应用对应样式', (variant, cls1, cls2) => {
    render(<Button variant={variant}>{variant}</Button>)
    const btn = screen.getByRole('button', { name: variant })
    expect(btn).toHaveClass(cls1, cls2)
  })

  it.each([
    ['sm', 'h-8', 'text-xs'],
    ['lg', 'h-10', 'px-8'],
    ['icon', 'h-9', 'w-9'],
  ] as const)('size=%s 应用对应样式', (size, cls1, cls2) => {
    render(<Button size={size} aria-label={size} />)
    const btn = screen.getByRole('button', { name: size })
    expect(btn).toHaveClass(cls1, cls2)
  })

  it('自定义 className 通过 cn/twMerge 覆盖默认冲突类', () => {
    render(<Button className="h-12 bg-emerald-600">自定义</Button>)
    const btn = screen.getByRole('button', { name: '自定义' })
    expect(btn).toHaveClass('h-12', 'bg-emerald-600')
    expect(btn).not.toHaveClass('h-9', 'bg-teal-blue')
    expect(btn).toHaveClass('inline-flex')
  })

  it('透传原生 button 属性（type/title/aria/data-*）', () => {
    render(<Button type="submit" title="提交提示" aria-label="提交按钮" data-testid="my-btn">文字</Button>)
    const btn = screen.getByTestId('my-btn')
    expect(btn).toHaveAttribute('type', 'submit')
    expect(btn).toHaveAttribute('title', '提交提示')
    expect(btn).toHaveAttribute('aria-label', '提交按钮')
    expect(screen.getByRole('button', { name: '提交按钮' })).toBe(btn)
  })

  it('点击触发 onClick', () => {
    const onClick = vi.fn()
    render(<Button onClick={onClick}>点击</Button>)
    fireEvent.click(screen.getByRole('button', { name: '点击' }))
    expect(onClick).toHaveBeenCalledTimes(1)
  })

  it('disabled 时不可点击且带 disabled 样式', () => {
    const onClick = vi.fn()
    render(<Button disabled onClick={onClick}>禁用</Button>)
    const btn = screen.getByRole('button', { name: '禁用' })
    expect(btn).toBeDisabled()
    expect(btn).toHaveClass('disabled:opacity-50', 'disabled:pointer-events-none')
    fireEvent.click(btn)
    expect(onClick).not.toHaveBeenCalled()
  })

  it('forwardRef 转发到真实 button 元素，且 displayName 正确', () => {
    const ref = createRef<HTMLButtonElement>()
    render(<Button ref={ref}>引用</Button>)
    expect(ref.current).toBe(screen.getByRole('button', { name: '引用' }))
    expect(Button.displayName).toBe('Button')
  })

  it('variant 与 size 与 className 可组合', () => {
    render(<Button variant="outline" size="lg" className="rounded-full">组合</Button>)
    const btn = screen.getByRole('button', { name: '组合' })
    expect(btn).toHaveClass('border', 'h-10', 'px-8', 'rounded-full')
    expect(btn).not.toHaveClass('rounded-md')
  })
})
