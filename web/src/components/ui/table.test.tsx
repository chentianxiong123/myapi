import { describe, it, expect, vi } from 'vitest'
import { render, screen, fireEvent } from '@testing-library/react'
import { createRef } from 'react'
import {
  Table, TableHeader, TableBody, TableRow, TableHead, TableCell,
} from '@/components/ui/table'

describe('Table（UI 原子组件）', () => {
  it('组合渲染完整表格，各子组件基础样式正确', () => {
    const { container } = render(
      <Table data-testid="table">
        <TableHeader>
          <TableRow><TableHead scope="col">列一</TableHead><TableHead>列二</TableHead></TableRow>
        </TableHeader>
        <TableBody>
          <TableRow><TableCell>单元格一</TableCell><TableCell>单元格二</TableCell></TableRow>
        </TableBody>
      </Table>
    )
    expect(screen.getByTestId('table').tagName).toBe('TABLE')
    expect(screen.getByTestId('table')).toHaveClass('w-full', 'caption-bottom', 'text-sm')
    expect(container.querySelector('div.relative.w-full.overflow-auto')).toBeInTheDocument()
    expect(container.querySelector('thead')).toHaveClass('[&_tr]:border-b')
    expect(container.querySelector('tbody')).toHaveClass('[&_tr:last-child]:border-0')
    expect(container.querySelectorAll('tr')).toHaveLength(2)
    expect(container.querySelectorAll('tr')[0]).toHaveClass('border-b', 'hover:bg-gray-50')
    const th = screen.getByText('列一')
    expect(th.tagName).toBe('TH')
    expect(th).toHaveClass('h-10', 'px-2', 'text-left', 'font-medium', 'text-gray-500')
    expect(th).toHaveAttribute('scope', 'col')
    const td = screen.getByText('单元格一')
    expect(td.tagName).toBe('TD')
    expect(td).toHaveClass('p-2')
  })

  it('Table 自定义 className 与 ref', () => {
    const ref = createRef<HTMLTableElement>()
    render(<Table ref={ref} className="text-xs" data-testid="t1" />)
    const table = screen.getByTestId('t1')
    expect(table).toHaveClass('text-xs')
    expect(table).not.toHaveClass('text-sm')
    expect(ref.current).toBe(table)
  })

  it('TableHeader/TableBody/TableRow/TableHead/TableCell 均支持 className 与 ref', () => {
    const headRef = createRef<HTMLTableSectionElement>()
    const bodyRef = createRef<HTMLTableSectionElement>()
    const rowRef = createRef<HTMLTableRowElement>()
    const thRef = createRef<HTMLTableCellElement>()
    const tdRef = createRef<HTMLTableCellElement>()
    render(
      <Table>
        <TableHeader ref={headRef} className="bg-gray-50" data-testid="thead">
          <TableRow><TableHead ref={thRef} className="text-gray-900 dark:text-white" data-testid="th" /></TableRow>
        </TableHeader>
        <TableBody ref={bodyRef} className="bg-white" data-testid="tbody">
          <TableRow ref={rowRef} className="bg-gray-100" data-testid="tr">
            <TableCell ref={tdRef} className="p-4" data-testid="td" />
          </TableRow>
        </TableBody>
      </Table>
    )
    expect(screen.getByTestId('thead')).toHaveClass('bg-gray-50')
    expect(screen.getByTestId('tbody')).toHaveClass('bg-white')
    expect(screen.getByTestId('tr')).toHaveClass('bg-gray-100')
    expect(screen.getByTestId('th')).toHaveClass('text-gray-900 dark:text-white')
    expect(screen.getByTestId('td')).toHaveClass('p-4')
    expect(screen.getByTestId('td')).not.toHaveClass('p-2')
    expect(headRef.current).toBe(screen.getByTestId('thead'))
    expect(bodyRef.current).toBe(screen.getByTestId('tbody'))
    expect(rowRef.current).toBe(screen.getByTestId('tr'))
    expect(thRef.current).toBe(screen.getByTestId('th'))
    expect(tdRef.current).toBe(screen.getByTestId('td'))
  })

  it('TableRow 的 onClick 与 TableCell 的 colSpan 等原生属性透传', () => {
    const onClick = vi.fn()
    render(
      <Table>
        <TableBody>
          <TableRow onClick={onClick} data-testid="row">
            <TableCell colSpan={2} data-testid="cell">跨两列</TableCell>
          </TableRow>
        </TableBody>
      </Table>
    )
    expect(screen.getByTestId('cell')).toHaveAttribute('colspan', '2')
    fireEvent.click(screen.getByTestId('row'))
    expect(onClick).toHaveBeenCalledTimes(1)
  })

  it('各子组件 displayName 正确', () => {
    expect(Table.displayName).toBe('Table')
    expect(TableHeader.displayName).toBe('TableHeader')
    expect(TableBody.displayName).toBe('TableBody')
    expect(TableRow.displayName).toBe('TableRow')
    expect(TableHead.displayName).toBe('TableHead')
    expect(TableCell.displayName).toBe('TableCell')
  })
})
