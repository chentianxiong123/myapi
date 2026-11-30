import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, fireEvent, waitFor } from '@testing-library/react'
import i18n from 'i18next'
import Settings from '@/pages/Settings'
import { ThemeProvider } from '@/contexts/ThemeContext'

/**
 * Settings 版本读后端 /api/system/status（真实版本不写死），失败保持「—」不影响设置页。
 * 覆盖主题/语言交互与「后端不可达也不崩」。
 */
describe('Settings 页（设置）', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
    localStorage.clear()
    document.documentElement.classList.remove('dark')
    void i18n.changeLanguage('zh')
  })

  it('渲染外观 / 语言 / 关于；版本号读后端真实值，失败显示—不造假', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true, json: async () => ({ ok: true, version: { myapi: '1.4.0', adapters: 10, agent_sync: '1.0.0' } }),
    })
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
    expect(await screen.findByText('1.4.0')).toBeInTheDocument()  // 后端真版本，不再写死 0.1.0
    expect(screen.getByText('myapi · 个人网关 + 下发器')).toBeInTheDocument()
    expect(screen.getByText('一体化（网关 + 下发器）')).toBeInTheDocument()
    expect(fetchMock).toHaveBeenCalledWith('/api/system/status')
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
    // 无后端 mock，版本保持 —，不写死假版本号
    expect(screen.getByText('—')).toBeInTheDocument()
  })
})
