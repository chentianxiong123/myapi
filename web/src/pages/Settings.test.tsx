import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import i18n from 'i18next'
import Settings from '@/pages/Settings'
import { ThemeProvider } from '@/contexts/ThemeContext'

/**
 * Settings 是纯前端页面：不调用任何 API（见 src/pages/Settings.tsx）。
 * 这里用 fetch 全部失败来验证「后端不可达也不影响设置页」，并覆盖主题/语言交互。
 */
describe('Settings 页（设置：无 API 依赖）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    localStorage.clear()
    document.documentElement.classList.remove('dark')
    void i18n.changeLanguage('zh')
  })

  it('渲染外观 / 语言 / 关于等静态文本与版本号；fetch 失败也不发请求', async () => {
    const fetchMock = vi.fn().mockRejectedValue(new Error('no backend'))
    vi.stubGlobal('fetch', fetchMock)

    render(<ThemeProvider><Settings /></ThemeProvider>)

    expect(await screen.findByText('设置')).toBeInTheDocument()
    expect(screen.getByText('外观')).toBeInTheDocument()
    expect(screen.getByText('主题')).toBeInTheDocument()
    expect(screen.getByText('语言')).toBeInTheDocument()
    expect(screen.getByText('浅色')).toBeInTheDocument()
    expect(screen.getByText('深色')).toBeInTheDocument()
    expect(screen.getByText('系统')).toBeInTheDocument()
    expect(screen.getByText('中文')).toBeInTheDocument()
    expect(screen.getByText('English')).toBeInTheDocument()
    expect(screen.getByText('关于')).toBeInTheDocument()
    expect(screen.getByText('版本')).toBeInTheDocument()
    expect(screen.getByText('0.1.0')).toBeInTheDocument()
    expect(screen.getByText('myapi · 个人网关 + 下发器')).toBeInTheDocument()
    expect(screen.getByText('一体化（网关 + 下发器）')).toBeInTheDocument()
    // 纯前端页面，一次 API 都不打
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('点击深色/浅色切换主题，写入 localStorage 并更新 html.dark', async () => {
    render(<ThemeProvider><Settings /></ThemeProvider>)

    fireEvent.click(await screen.findByText('深色'))
    await waitFor(() => expect(localStorage.getItem('theme')).toBe('dark'))
    expect(document.documentElement.classList.contains('dark')).toBe(true)

    fireEvent.click(screen.getByText('浅色'))
    await waitFor(() => expect(localStorage.getItem('theme')).toBe('light'))
    expect(document.documentElement.classList.contains('dark')).toBe(false)

    fireEvent.click(screen.getByText('系统'))
    await waitFor(() => expect(localStorage.getItem('theme')).toBe('system'))
  })

  it('点击 English / 中文 切换 i18n 语言并持久化', async () => {
    render(<ThemeProvider><Settings /></ThemeProvider>)

    fireEvent.click(await screen.findByText('English'))
    await waitFor(() => expect(i18n.language).toBe('en'))
    expect(localStorage.getItem('language')).toBe('en')

    fireEvent.click(screen.getByText('中文'))
    await waitFor(() => expect(i18n.language).toBe('zh'))
    expect(localStorage.getItem('language')).toBe('zh')
  })

  it('没有 ThemeProvider 时用默认 context 也能渲染不崩', async () => {
    render(<Settings />)
    expect(await screen.findByText('设置')).toBeInTheDocument()
    expect(screen.getByText('0.1.0')).toBeInTheDocument()
  })
})
