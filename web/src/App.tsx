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
import Status from './pages/Status'
import Sidebar from './components/Sidebar'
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

  return (
    <div className="flex h-screen overflow-hidden">
      <Sidebar active={tab} onSelect={select} />
      <main className="flex-1 overflow-y-auto p-4 pt-16 md:p-6 md:pt-6">
        <Toast />
        <Page />
      </main>
    </div>
  )
}
