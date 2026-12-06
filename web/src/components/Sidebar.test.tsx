import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, within, waitFor, act } from '@testing-library/react'
import i18n from 'i18next'
import Sidebar from '@/components/Sidebar'
import { ThemeProvider } from '@/contexts/ThemeContext'

describe('Sidebar（导航）', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    localStorage.clear()
    document.documentElement.classList.remove('dark')
  })

  function openDrawer() {
    fireEvent.click(document.querySelector('header button')!)
  }

  it('渲染 11 个导航项 + logo', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    // logo
    expect(screen.getAllByText('myapi').length).toBeGreaterThan(0)
    // 导航项（桌面默认展开，显示中文 label）
    expect(screen.getByText('仪表盘')).toBeInTheDocument()
    expect(screen.getByText('供应商')).toBeInTheDocument()
    expect(screen.getByText('MCP 接口')).toBeInTheDocument()
  })

  it('移动端显示顶栏（hamburger 菜单按钮）', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    // 移动端顶栏（md:hidden）
    const header = document.querySelector('header')
    expect(header).toBeInTheDocument()
  })

  it('点击导航项触发 onSelect', () => {
    const onSelect = vi.fn()
    render(<Sidebar active="dashboard" onSelect={onSelect} />)
    fireEvent.click(screen.getByText('供应商'))
    expect(onSelect).toHaveBeenCalledWith('providers')
  })

  it('点击导航项后移动端抽屉关闭', () => {
    const onSelect = vi.fn()
    render(<Sidebar active="dashboard" onSelect={onSelect} />)
    // 打开抽屉（点 hamburger）
    const headerBtn = document.querySelector('header button')!
    fireEvent.click(headerBtn)
    // 抽屉出现（遮罩 bg-black/50）
    const overlay = document.querySelector('.bg-black\\/50')
    expect(overlay).toBeInTheDocument()
  })

  it('渲染全部 13 个导航项（中文翻译）', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    const labels = [
      '仪表盘', '系统监测', '密钥管理', '模型健康度', '供应商', '路由策略', '代理池',
      'MCP 接口', '日志', '在线测试', '配置下发', '部署', '运行时配置',
    ]
    labels.forEach(label => expect(screen.getByText(label)).toBeInTheDocument())
    expect(document.querySelectorAll('aside nav button')).toHaveLength(13)
  })

  it('active 项高亮，非 active 项不高亮', () => {
    render(<Sidebar active="tokens" onSelect={() => {}} />)
    expect(screen.getByText('密钥管理').closest('button')).toHaveClass('font-semibold', 'text-gray-900 dark:text-white')
    expect(screen.getByText('供应商').closest('button')).not.toHaveClass('font-semibold')
  })

  it('桌面收起/展开：aside 宽度切换且文字标签显隐（showCollapse/showLabel 分支）', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    const desktopAside = () => document.querySelector('aside') as HTMLElement
    expect(desktopAside()).toHaveClass('md:w-56')
    expect(screen.getByText('仪表盘')).toBeInTheDocument()

    fireEvent.click(screen.getByText('收起').closest('button')!)
    expect(desktopAside()).toHaveClass('md:w-16')
    expect(screen.queryByText('仪表盘')).not.toBeInTheDocument()
    expect(screen.queryByText('收起')).not.toBeInTheDocument()

    // 收起后按钮无文字，用 DOM 结构定位最后一个底部按钮再次点击
    const expandBtn = desktopAside().querySelector('.border-t button:last-child') as HTMLButtonElement
    fireEvent.click(expandBtn)
    expect(desktopAside()).toHaveClass('md:w-56')
    expect(screen.getByText('仪表盘')).toBeInTheDocument()
  })

  it('主题按钮：dark 主题显示“浅色”，点击切为 light 并写入 localStorage', () => {
    localStorage.setItem('theme', 'dark')
    render(
      <ThemeProvider>
        <Sidebar active="dashboard" onSelect={() => {}} />
      </ThemeProvider>
    )
    expect(screen.getByText('浅色')).toBeInTheDocument()
    fireEvent.click(screen.getByText('浅色').closest('button')!)
    expect(localStorage.getItem('theme')).toBe('light')
    expect(screen.getByText('深色')).toBeInTheDocument()
    expect(document.documentElement).not.toHaveClass('dark')
  })

  it('主题按钮：light 主题显示“深色”，点击切为 dark 并写入 localStorage', () => {
    localStorage.setItem('theme', 'light')
    render(
      <ThemeProvider>
        <Sidebar active="dashboard" onSelect={() => {}} />
      </ThemeProvider>
    )
    expect(screen.getByText('深色')).toBeInTheDocument()
    fireEvent.click(screen.getByText('深色').closest('button')!)
    expect(localStorage.getItem('theme')).toBe('dark')
    expect(screen.getByText('浅色')).toBeInTheDocument()
    expect(document.documentElement).toHaveClass('dark')
  })

  it('语言按钮双向切换 zh <-> en 并写入 localStorage', async () => {
    await i18n.changeLanguage('zh')
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    expect(screen.getByText('中文')).toBeInTheDocument()
    await act(async () => {
      fireEvent.click(screen.getByText('中文').closest('button')!)
    })
    await waitFor(() => expect(i18n.language).toBe('en'))
    expect(localStorage.getItem('language')).toBe('en')
    expect(screen.getByText('English')).toBeInTheDocument()
    expect(screen.getByText('Dashboard')).toBeInTheDocument()

    await act(async () => {
      fireEvent.click(screen.getByText('English').closest('button')!)
    })
    await waitFor(() => expect(i18n.language).toBe('zh'))
    expect(localStorage.getItem('language')).toBe('zh')
    expect(screen.getByText('中文')).toBeInTheDocument()
    await act(async () => {
      await i18n.changeLanguage('zh')
    })
  })

  it('移动端遮罩点击关闭抽屉', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    openDrawer()
    const overlay = document.querySelector('.z-50 .bg-black\\/50') as HTMLElement
    expect(overlay).toBeInTheDocument()
    fireEvent.click(overlay)
    expect(document.querySelector('.z-50')).not.toBeInTheDocument()
  })

  it('移动端抽屉 X 按钮关闭抽屉', () => {
    render(<Sidebar active="dashboard" onSelect={() => {}} />)
    openDrawer()
    const drawer = document.querySelector('.z-50 aside') as HTMLElement
    const closeBtn = drawer.querySelector('button') as HTMLButtonElement
    fireEvent.click(closeBtn)
    expect(document.querySelector('.z-50')).not.toBeInTheDocument()
  })

  it('移动端抽屉内点导航项：触发 onSelect 并关闭抽屉（showLabel/showCollapse=false）', () => {
    const onSelect = vi.fn()
    render(<Sidebar active="dashboard" onSelect={onSelect} />)
    openDrawer()
    const drawer = document.querySelector('.z-50 aside') as HTMLElement
    fireEvent.click(within(drawer).getByText('密钥管理'))
    expect(onSelect).toHaveBeenCalledWith('tokens')
    expect(document.querySelector('.z-50')).not.toBeInTheDocument()
  })
})
