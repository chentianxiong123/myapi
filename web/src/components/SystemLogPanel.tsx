import { useEffect, useState } from 'react'
import { RefreshCw, X } from 'lucide-react'

/** 后端 /api/system-logs 行：网关自身事件（启动/错误/整流/退化/rollup），非 API 请求日志。 */
type SysLog = { ts: string; level: string; event: string; message: string }

const LEVEL_STYLE: Record<string, string> = {
  error: 'bg-red-100 text-red-700 dark:bg-red-900/40 dark:text-red-300',
  warn: 'bg-amber-100 text-amber-700 dark:bg-amber-900/40 dark:text-amber-300',
  info: 'bg-teal-100 text-teal-700 dark:bg-teal-900/40 dark:text-teal-300',
}

export default function SystemLogPanel() {
  const [logs, setLogs] = useState<SysLog[]>([])
  const [loading, setLoading] = useState(true)
  const [refreshing, setRefreshing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [level, setLevel] = useState('all')

  async function load() {
    setRefreshing(true)
    setError(null)
    try {
      const res = await fetch('/api/system-logs?limit=200')
      if (!res.ok) throw new Error(`${res.status} ${res.statusText}`)
      const data = await res.json()
      if (data.error) throw new Error(data.error.message || '后端错误')
      setLogs(Array.isArray(data.logs) ? data.logs : [])
    } catch (e) {
      setLogs([])
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setLoading(false)
      setRefreshing(false)
    }
  }

  useEffect(() => { load() }, [])

  const shown = level === 'all' ? logs : logs.filter(l => l.level === level)

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-gray-200 bg-white p-3 dark:border-gray-700 dark:bg-gray-800">
        <div className="flex items-center gap-2 text-sm text-gray-500">
          <span>系统事件（启动 / 错误 / 整流 / 退化 / 聚合）</span>
          <select value={level} onChange={e => setLevel(e.target.value)}
            className="rounded border border-gray-300 px-2 py-1 text-xs dark:border-gray-600 dark:bg-gray-700">
            <option value="all">全部等级</option>
            <option value="error">error</option>
            <option value="warn">warn</option>
            <option value="info">info</option>
          </select>
          <span className="text-xs text-gray-400">共 {shown.length} 条</span>
        </div>
        <button onClick={load} disabled={refreshing}
          className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1.5 text-sm hover:bg-gray-50 disabled:opacity-50 dark:border-gray-600 dark:hover:bg-gray-700">
          <RefreshCw className={`h-4 w-4 ${refreshing ? 'animate-spin' : ''}`} />刷新
        </button>
      </div>

      {error && (
        <div className="flex items-start gap-2 rounded-lg border border-red-300 bg-red-50 px-4 py-3 text-sm text-red-700 dark:border-red-700 dark:bg-red-900/30 dark:text-red-300">
          <X className="mt-0.5 h-4 w-4 shrink-0" />
          <div>系统日志加载失败：{error}</div>
        </div>
      )}

      {!loading && shown.length === 0 && !error && (
        <div className="rounded-xl border border-gray-200 bg-white p-8 text-center text-sm text-gray-400 dark:border-gray-700 dark:bg-gray-800">
          暂无系统事件（或当前等级无记录）
        </div>
      )}

      <div className="overflow-hidden rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        {shown.map((l, i) => (
          <div key={`${l.ts}-${i}`} className="flex flex-wrap items-start gap-x-3 gap-y-1 border-b border-gray-100 px-3 py-2 text-xs last:border-0 dark:border-gray-700/60">
            <span className="shrink-0 font-mono text-gray-400">{l.ts}</span>
            <span className={`shrink-0 rounded px-1.5 py-0.5 font-mono ${LEVEL_STYLE[l.level] ?? ''}`}>{l.level}</span>
            <span className="shrink-0 font-mono text-gray-500">{l.event}</span>
            <span className="min-w-0 flex-1 break-all text-gray-700 dark:text-gray-200">{l.message}</span>
          </div>
        ))}
      </div>
    </div>
  )
}
