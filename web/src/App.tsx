import { useEffect, useState } from 'react'
import Dashboard from './pages/Dashboard'
import Config from './pages/Config'
import Providers from './pages/Providers'
import ProxyPools from './pages/ProxyPools'
import Mcp from './pages/Mcp'
import Routing from './pages/Routing'
import Models from './pages/Models'
import Logs from './pages/Logs'
import Chat from './pages/Chat'
import Sync from './pages/Sync'
import Tokens from './pages/Tokens'
import Deploy from './pages/Deploy'
import Login from './pages/Login'
import Status from './pages/Status'
import Sidebar from './components/Sidebar'
import AppHeader from './components/AppHeader'
import Toast from './components/Toast'

// 页面路由表：hash (#/xxx) 驱动，支持深链、刷新保持、浏览器前进后退，零依赖
const PAGES: Record<string, () => JSX.Element> = {
  dashboard: Dashboard,
  status: Status,
  models: Models,
  tokens: Tokens,
  providers: Providers,
  proxypools: ProxyPools,
  mcp: Mcp,
  routing: Routing,
  logs: Logs,
  chat: Chat,
  sync: Sync,
  deploy: Deploy,
  config: Config,
}

function tabFromHash(): string {
  const raw = window.location.hash.replace(/^#\/?/, '')
  return raw && raw in PAGES ? raw : 'dashboard'
}

export default function App() {
  const [tab, setTab] = useState(tabFromHash)
  // 面板登录态（可关闭：enabled=false 直接进面板）
  const [auth, setAuth] = useState<{ loading: boolean; enabled: boolean; authed: boolean }>({
    loading: true,
    enabled: false,
    authed: true,
  })

  useEffect(() => {
    fetch('/api/me')
      .then(r => r.json())
      .then(d =>
        setAuth({ loading: false, enabled: !!d.enabled, authed: !!d.authenticated }),
      )
      .catch(() => setAuth({ loading: false, enabled: false, authed: true }))
  }, [])

  // 同步 URL → state（前进/后退/手动改 hash）
  useEffect(() => {
    const onHash = () => setTab(tabFromHash())
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  }, [])

  // state → URL（点击导航），用 history.replaceState 避免重复历史项干扰后退
  function select(id: string) {
    setTab(id)
    const next = `#/${id}`
    if (window.location.hash !== next) window.location.hash = next
  }

  const Page = PAGES[tab] || Dashboard

  if (auth.loading) {
    return (
      <div className="flex h-svh items-center justify-center text-sm text-gray-400">加载中…</div>
    )
  }
  // 未登录（启用鉴权但无有效会话）：显示登录页
  if (auth.enabled && !auth.authed) {
    return <Login onSuccess={() => setAuth(prev => ({ ...prev, authed: true }))} />
  }

  // 布局（对齐 newapi）：整页 flex-col 锁死不滚动；顶栏固定；下方 side+main 占满剩余高度；
  // 只有 main 内部滚动。min-h-0 是让 flex 子项可收缩、内部滚动生效的关键；
  // 100svh 避开移动端地址栏导致的裁切。
  return (
    <div className="flex h-svh flex-col overflow-hidden">
      <AppHeader active={tab} showLogout={auth.enabled} />
      <div className="flex min-h-0 flex-1">
        <Sidebar active={tab} onSelect={select} />
        {/* 移动端：给 Sidebar 自带的 fixed 顶栏留位（不随 main 滚动）。
            min-w-0 关键：flex 子项默认 min-width:auto 会被内部宽内容撑破，导致整页横向溢出。 */}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col pt-[var(--app-header-height,3.5rem)] md:pt-0">
          {/* main 不滚动：overflow-hidden。滚动交给每个页面自己的内部容器（页面根 div 加 h-full overflow-y-auto） */}
          <main className="min-h-0 flex-1 overflow-hidden">
            <Toast />
            <Page />
          </main>
        </div>
      </div>
    </div>
  )
}
