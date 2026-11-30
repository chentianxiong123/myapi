import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import { Dialog } from '@/components/ui/dialog'

describe('Dialog（UI 原子组件）', () => {
  const onClose = vi.fn()

  beforeEach(() => {
    onClose.mockClear()
  })

  it('open=false 时不渲染任何内容（提前 return null）', () => {
    const { container } = render(<Dialog open={false} onClose={onClose}>内容</Dialog>)
    expect(container).toBeEmptyDOMElement()
    expect(screen.queryByText('内容')).not.toBeInTheDocument()
  })

  it('open=true 且有 title 时渲染遮罩、标题与 children', () => {
    const { container } = render(
      <Dialog open onClose={onClose} title="对话框标题"><p>对话框内容</p></Dialog>
    )
    expect(screen.getByRole('heading', { name: '对话框标题' })).toBeInTheDocument()
    expect(screen.getByText('对话框内容')).toBeInTheDocument()
    const overlay = container.firstElementChild as HTMLElement
    expect(overlay).toHaveClass('fixed', 'inset-0', 'z-50', 'bg-black/50')
    expect(overlay.firstElementChild).toHaveClass('max-w-lg', 'rounded-xl', 'bg-white')
  })

  it('点击遮罩触发 onClose', () => {
    const { container } = render(<Dialog open onClose={onClose} title="标题">内容</Dialog>)
    const overlay = container.firstElementChild as HTMLElement
    fireEvent.click(overlay)
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('点击面板内部不触发 onClose（stopPropagation）', () => {
    const { container } = render(<Dialog open onClose={onClose} title="标题">内容</Dialog>)
    const panel = (container.firstElementChild as HTMLElement).firstElementChild as HTMLElement
    fireEvent.click(panel)
    expect(onClose).not.toHaveBeenCalled()
  })

  it('点击右上角关闭按钮触发 onClose', () => {
    render(<Dialog open onClose={onClose} title="标题">内容</Dialog>)
    const buttons = screen.getAllByRole('button')
    expect(buttons).toHaveLength(1)
    fireEvent.click(buttons[0])
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('无 title 时不渲染标题头与关闭按钮，但仍渲染 children', () => {
    const { container } = render(<Dialog open onClose={onClose}><p>只有内容</p></Dialog>)
    expect(screen.queryByRole('heading')).not.toBeInTheDocument()
    expect(screen.queryByRole('button')).not.toBeInTheDocument()
    expect(screen.getByText('只有内容')).toBeInTheDocument()
    const panel = (container.firstElementChild as HTMLElement).firstElementChild as HTMLElement
    expect(panel.querySelector('.mb-4')).not.toBeInTheDocument()
  })

  it('title 为空字符串时同样不渲染标题头', () => {
    render(<Dialog open onClose={onClose} title="">空标题</Dialog>)
    expect(screen.queryByRole('heading')).not.toBeInTheDocument()
    expect(screen.getByText('空标题')).toBeInTheDocument()
  })

  it('children 可以是任意 ReactNode（元素数组）', () => {
    render(<Dialog open onClose={onClose}><span>A</span><span>B</span></Dialog>)
    expect(screen.getByText('A')).toBeInTheDocument()
    expect(screen.getByText('B')).toBeInTheDocument()
  })
})
