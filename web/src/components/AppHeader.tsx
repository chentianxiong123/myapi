import { useTranslation } from 'react-i18next'
import { Activity, Sun, Moon, Languages, LogOut } from 'lucide-react'
import { useTheme } from '@/contexts/ThemeContext'

// 各路由对应的标题 key（与 Sidebar 导航一致）
const TITLES: Record<string, string> = {
  dashboard: 'nav.dashboard',
  status: 'nav.status',
  tokens: 'nav.tokens',
  models: 'nav.models',
  providers: 'nav.providers',
  routing: 'nav.routing',
  proxypools: 'nav.proxypools',
  mcp: 'nav.mcp',
  logs: 'nav.logs',
  chat: 'nav.chat',
  sync: 'nav.sync',
  deploy: 'nav.deploy',
  config: 'nav.config',
}

/**
 * 桌面固定顶栏（≥md）。移动端顶栏由 Sidebar 自带的 hamburger header 承担（md:hidden）。
 * 高度 h-14（3.5rem）与 Sidebar 移动端顶栏一致，App 布局用 CSS 变量 --app-header-height 锁定。
 */
export default function AppHeader({ active, showLogout = false }: { active: string; showLogout?: boolean }) {
  const { t, i18n } = useTranslation()
  const { theme, setTheme } = useTheme()

  function toggleTheme() { setTheme(theme === 'dark' ? 'light' : 'dark') }
  function toggleLanguage() {
    const next = i18n.language === 'zh' ? 'en' : 'zh'
    i18n.changeLanguage(next)
    localStorage.setItem('language', next)
  }

  function logout() {
    fetch('/api/logout', { method: 'POST' })
      .catch(() => {})
      .finally(() => window.location.reload())
  }

  return (
    <header
      className="relative z-30 hidden h-[var(--app-header-height,3.5rem)] shrink-0 items-center gap-3 border-b border-gray-200 bg-white px-5 md:flex dark:border-gray-700 dark:bg-gray-800"
    >
      <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-gray-900 text-xs font-bold text-white">MY</div>
      <span className="font-bold">myapi</span>
      <span className="mx-1 h-4 w-px bg-gray-200 dark:bg-gray-700" />
      <span className="flex items-center gap-1.5 text-sm text-gray-500 dark:text-gray-400">
        <Activity className="h-3.5 w-3.5" />
        {t(TITLES[active] || 'nav.dashboard')}
      </span>
      <div className="ml-auto flex items-center gap-1">
        <button onClick={toggleTheme} title="切换主题"
          className="rounded-lg p-1.5 text-gray-500 hover:bg-gray-100 dark:text-gray-400 dark:hover:bg-gray-700">
          {theme === 'dark' ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
        </button>
        <button onClick={toggleLanguage} title="切换语言"
          className="rounded-lg p-1.5 text-gray-500 hover:bg-gray-100 dark:text-gray-400 dark:hover:bg-gray-700">
          <Languages className="h-4 w-4" />
        </button>
        {showLogout && (
          <button onClick={logout} title="退出登录"
            className="rounded-lg p-1.5 text-gray-500 hover:bg-gray-100 dark:text-gray-400 dark:hover:bg-gray-700">
            <LogOut className="h-4 w-4" />
          </button>
        )}
      </div>
    </header>
  )
}
