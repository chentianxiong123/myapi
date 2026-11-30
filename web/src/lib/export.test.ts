import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { exportJSON, exportCSV } from '@/lib/export'

const OBJECT_URL = 'blob:http://localhost/mock-object-url'

type SpyFn = ReturnType<typeof vi.fn>

describe('lib/export（导出工具）', () => {
  let createObjectURL: SpyFn
  let revokeObjectURL: SpyFn
  let clickSpy: ReturnType<typeof vi.spyOn>
  let anchors: HTMLAnchorElement[]
  let realCreateElement: typeof document.createElement

  beforeEach(() => {
    anchors = []
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true, writable: true, value: vi.fn(() => OBJECT_URL),
    })
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true, writable: true, value: vi.fn(),
    })
    createObjectURL = URL.createObjectURL as unknown as SpyFn
    revokeObjectURL = URL.revokeObjectURL as unknown as SpyFn

    // 阻止 jsdom 触发真实导航，同时捕获被创建的 <a> 元素
    clickSpy = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {})
    realCreateElement = document.createElement.bind(document)
    vi.spyOn(document, 'createElement').mockImplementation(((tag: string, options?: ElementCreationOptions) => {
      const el = realCreateElement(tag, options)
      if (tag.toLowerCase() === 'a') anchors.push(el as HTMLAnchorElement)
      return el
    }) as typeof document.createElement)
  })

  afterEach(() => {
    vi.restoreAllMocks()
  })

  it('exportJSON：序列化为缩进 2 空格的 JSON Blob 并触发下载', async () => {
    const data = { name: '测试', nested: { a: 1 }, list: [1, 2] }
    exportJSON(data, 'report')

    expect(createObjectURL).toHaveBeenCalledTimes(1)
    const blob = createObjectURL.mock.calls[0][0] as Blob
    expect(blob).toBeInstanceOf(Blob)
    expect(blob.type).toBe('application/json')
    expect(await blob.text()).toBe(JSON.stringify(data, null, 2))

    expect(anchors).toHaveLength(1)
    expect(anchors[0].download).toBe('report.json')
    expect(anchors[0].href).toBe(OBJECT_URL)
    expect(clickSpy).toHaveBeenCalledTimes(1)
    expect(revokeObjectURL).toHaveBeenCalledTimes(1)
    expect(revokeObjectURL).toHaveBeenCalledWith(OBJECT_URL)

    // 顺序：createObjectURL -> click -> revokeObjectURL
    expect(createObjectURL.mock.invocationCallOrder[0])
      .toBeLessThan(clickSpy.mock.invocationCallOrder[0])
    expect(clickSpy.mock.invocationCallOrder[0])
      .toBeLessThan(revokeObjectURL.mock.invocationCallOrder[0])
  })

  it('exportJSON：支持数组与原始值', async () => {
    exportJSON([1, 'a', null], 'arr')
    const blob = createObjectURL.mock.calls[0][0] as Blob
    expect(await blob.text()).toBe('[\n  1,\n  "a",\n  null\n]')
    expect(anchors[0].download).toBe('arr.json')
  })

  it('exportCSV：带 BOM 的表头 + JSON 引号转义的数据行', async () => {
    const rows = [
      { name: '张三', age: 30, note: null },
      { name: 'a,b', age: 0, note: undefined },
      { name: 'he said "hi"', age: false, note: true },
    ]
    exportCSV(rows as any, 'rows')

    expect(createObjectURL).toHaveBeenCalledTimes(1)
    const blob = createObjectURL.mock.calls[0][0] as Blob
    expect(blob.type).toBe('text/csv;charset=utf-8')
    const expected = [
      'name,age,note',
      '"张三",30,""',
      '"a,b",0,""',
      '"he said \\"hi\\"",false,true',
    ].join('\n')
    // jsdom 的 blob.text() 会吞掉 BOM，改为检查原始字节 EF BB BF
    const bytes = new Uint8Array(await blob.arrayBuffer())
    expect(Array.from(bytes.slice(0, 3))).toEqual([0xef, 0xbb, 0xbf])
    expect(new TextDecoder().decode(bytes)).toBe(expected)
    expect(anchors[0].download).toBe('rows.csv')
    expect(anchors[0].href).toBe(OBJECT_URL)
    expect(clickSpy).toHaveBeenCalledTimes(1)
    expect(revokeObjectURL).toHaveBeenCalledWith(OBJECT_URL)
  })

  it('exportCSV：空数组直接返回，不创建 Blob/链接', () => {
    exportCSV([], 'empty')
    expect(createObjectURL).not.toHaveBeenCalled()
    expect(revokeObjectURL).not.toHaveBeenCalled()
    expect(anchors).toHaveLength(0)
    expect(clickSpy).not.toHaveBeenCalled()
  })

  it('exportCSV：表头取自第一行，后续行缺失字段写为空字符串', async () => {
    exportCSV([{ a: 1, b: 2 }, { a: 3 }, { b: 4 }] as any, 'sparse')
    const blob = createObjectURL.mock.calls[0][0] as Blob
    const bytes = new Uint8Array(await blob.arrayBuffer())
    expect(Array.from(bytes.slice(0, 3))).toEqual([0xef, 0xbb, 0xbf])
    expect(new TextDecoder().decode(bytes)).toBe('a,b\n1,2\n3,""\n"",4')
    expect(anchors[0].download).toBe('sparse.csv')
  })
})
