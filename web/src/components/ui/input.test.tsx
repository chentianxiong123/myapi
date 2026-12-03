import { describe, it, expect, vi } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import { createRef } from 'react'
import { Input } from '@/components/ui/input'

describe('Input（UI 原子组件）', () => {
  it('渲染 input 元素与基础样式', () => {
    render(<Input aria-label="基础输入框" />)
    const input = screen.getByLabelText('基础输入框')
    expect(input.tagName).toBe('INPUT')
    expect(input).toHaveClass(
      'flex', 'h-9', 'w-full', 'rounded-md', 'border', 'px-3', 'text-sm',
      'focus-visible:ring-teal-blue', 'disabled:opacity-50'
    )
  })

  it('自定义 className 通过 cn/twMerge 覆盖默认高度', () => {
    render(<Input aria-label="自定义" className="h-12 border-red-500" />)
    const input = screen.getByLabelText('自定义')
    expect(input).toHaveClass('h-12', 'border-red-500')
    expect(input).not.toHaveClass('h-9')
  })

  it.each(['text', 'password', 'email', 'number', 'search'] as const)('支持 type=%s', (type) => {
    render(<Input type={type} aria-label={'类型-' + type} />)
    expect(screen.getByLabelText('类型-' + type)).toHaveAttribute('type', type)
  })

  it('placeholder 与原生 value/onChange 交互', () => {
    const onChange = vi.fn()
    render(<Input aria-label="可输入" placeholder="请输入" value="abc" onChange={onChange} />)
    const input = screen.getByLabelText('可输入') as HTMLInputElement
    expect(input).toHaveAttribute('placeholder', '请输入')
    expect(input.value).toBe('abc')
    fireEvent.change(input, { target: { value: 'xyz' } })
    expect(onChange).toHaveBeenCalledTimes(1)
  })

  it('disabled 属性透传', () => {
    render(<Input aria-label="禁用输入" disabled />)
    expect(screen.getByLabelText('禁用输入')).toBeDisabled()
  })

  it('透传 name/id/readOnly/maxLength/data-* 等属性', () => {
    render(<Input data-testid="my-input" name="username" id="uid" readOnly maxLength={10} />)
    const input = screen.getByTestId('my-input')
    expect(input).toHaveAttribute('name', 'username')
    expect(input).toHaveAttribute('id', 'uid')
    expect(input).toHaveAttribute('readonly')
    expect(input).toHaveAttribute('maxlength', '10')
  })

  it('forwardRef 指向真实 input 元素，displayName 正确', () => {
    const ref = createRef<HTMLInputElement>()
    render(<Input ref={ref} aria-label="引用输入" />)
    expect(ref.current).toBe(screen.getByLabelText('引用输入'))
    expect(Input.displayName).toBe('Input')
  })
})
