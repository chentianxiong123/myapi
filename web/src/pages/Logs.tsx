import { useEffect, useState } from 'react'
import { RefreshCw, Filter, Download, ChevronDown, Check, X, Columns, ListFilter } from 'lucide-react'
import type { RequestLog } from '@/lib/types'
import { exportCSV, exportJSON } from '@/lib/export'
import RequestLogTable from '@/components/RequestLogTable'
import SystemLogPanel from '@/components/SystemLogPanel'
import {
  resolveRequestLogColumns, setRequestLogColumn, TOGGLEABLE_REQUEST_LOG_COLUMNS,
  STATUS_CODE_OPTIONS, type RequestLogColumnId,
} from '@/lib/requestLogColumns'
import { useLocalStorageState } from '@/hooks/useLocalStorageState'

/** 后端 /api/logs 行（gateway_logs::query_recent 返回）→ 前端 RequestLog 适配。
 * 后端缺的字段（app_type/key_name 等）显示 — / 未知，不猜测来源，不伪造数据。 */
function adaptLog(row: any, i: number): RequestLog {
  const inTok = row.input_tokens ?? 0
  const outTok = row.output_tokens ?? 0
  const cacheRead = row.cache_read_tokens ?? 0
  const cacheCreation = row.cache_creation_tokens ?? 0
  const latencyMs = row.latency_ms ?? 0
  const durationS = latencyMs / 1000
  return {
    id: row.id ?? `log-${i}`,
    timestamp: row.ts ?? '',
    model: row.model ?? '',
    request_model: row.request_model ?? undefined,
    provider: row.provider ?? '',
    app_type: row.app_type ?? '—',
    key_name: row.downstream_key ?? '未知',
    session_id: row.session_id ?? '',
    input_tokens: inTok,
    fresh_input_tokens: inTok,
    output_tokens: outTok,
    cache_read_tokens: cacheRead,
    cache_creation_tokens: cacheCreation,
    cache_hit_rate: inTok + cacheRead > 0 ? cacheRead / (inTok + cacheRead) : 0,
    real_total_tokens: inTok + outTok + cacheRead + cacheCreation,
    ttft_ms: row.ttft_ms ?? 0,
    latency_ms: latencyMs,
    duration_s: durationS,
    output_speed_tps: durationS > 0 ? outTok / durationS : 0,
    status_code: row.status ?? 0,
    error: row.error ?? null,
    is_stream: row.is_stream ?? true,
  }
}

export default function Logs() {
  const [view, setView] = useState<'requests' | 'system'>('requests')
  const [logs, setLogs] = useState<RequestLog[]>([])
  const [loading, setLoading] = useState(true)
  const [refreshing, setRefreshing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [filterModel, setFilterModel] = useState('')
  const [filterProvider, setFilterProvider] = useState('')
  const [filterError, setFilterError] = useState<'all' | 'error' | 'success'>('all')
  const [filterStatus, setFilterStatus] = useState<number | undefined>(undefined)
  // 用户配置持久化到浏览器 localStorage（列勾选、条数、每页条数），刷新后保留
  const [limit, setLimit] = useLocalStorageState<number>('myapi.logLimit', 100)
  const [colOverrides, setColOverrides] = useLocalStorageState<Record<string, boolean>>('myapi.logColumns', {})
  const [columns, setColumns] = useState<RequestLogColumnId[]>(() => resolveRequestLogColumns(colOverrides))
  const [openMenu, setOpenMenu] = useState<'status' | 'columns' | null>(null)
  // 分页（学 sub2api Pagination）
  const [page, setPage] = useState(1)
  const [pageSize, setPageSize] = useLocalStorageState<number>('myapi.logPageSize', 50)

  useEffect(() => { loadLogs() }, [limit])

  async function loadLogs() {
    setRefreshing(true)
    setError(null)
    try {
      const res = await fetch(`/api/logs?limit=${limit}`)
      if (!res.ok) throw new Error(`${res.status} ${res.statusText}`)
      const data = await res.json()
      if (data.error) throw new Error(data.error.message || '后端错误')
      const rows: any[] = data.logs ?? []
      setLogs(rows.map(adaptLog))
    } catch (e) {
      // 不伪造数据：失败时清空 + 记错误，让用户看到真实状态
      setLogs([])
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setLoading(false)
      setRefreshing(false)
    }
  }

  const filtered = logs.filter(log => {
    if (filterModel && !log.model.includes(filterModel)) return false
    if (filterProvider && !log.provider.includes(filterProvider)) return false
    if (filterError === 'error' && !log.error) return false
    if (filterError === 'success' && log.error) return false
    if (filterStatus !== undefined && log.status_code !== filterStatus) return false
    return true
  })

  function toggleColumn(id: RequestLogColumnId) {
    const next = setRequestLogColumn(colOverrides, id, !columns.includes(id))
    setColOverrides(next)
    setColumns(resolveRequestLogColumns(next))
  }

  // 分页计算（学 sub2api Pagination）
  const totalPages = Math.max(1, Math.ceil(filtered.length / pageSize))
  const paginated = filtered.slice((page - 1) * pageSize, page * pageSize)

  function visiblePages(): Array<number | string> {
    const pages: Array<number | string> = []
    const maxVisible = 7
    if (totalPages <= maxVisible) {
      for (let i = 1; i <= totalPages; i++) pages.push(i)
    } else {
      pages.push(1)
      const start = Math.max(2, page - 2)
      const end = Math.min(totalPages - 1, page + 2)
      if (start > 2) pages.push('...')
      for (let i = start; i <= end; i++) pages.push(i)
      if (end < totalPages - 1) pages.push('...')
      pages.push(totalPages)
    }
    return pages
  }

  function goToPage(p: number) {
    if (p >= 1 && p <= totalPages && p !== page) setPage(p)
  }

  const statusLabel = filterStatus === undefined ? '全部状态码' : String(filterStatus)
  const shownToggleable = TOGGLEABLE_REQUEST_LOG_COLUMNS.filter(({ id }) => columns.includes(id)).length

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div className="flex items-center gap-4">
          <h2 className="text-lg font-semibold">日志</h2>
          <div className="flex rounded-lg border border-gray-300 p-0.5 text-xs dark:border-gray-600">
            <button onClick={() => setView('requests')}
              className={`rounded-md px-3 py-1 ${view === 'requests' ? 'bg-teal-500 text-white' : 'text-gray-500 hover:bg-gray-100 dark:hover:bg-gray-700'}`}>请求日志</button>
            <button onClick={() => setView('system')}
              className={`rounded-md px-3 py-1 ${view === 'system' ? 'bg-teal-500 text-white' : 'text-gray-500 hover:bg-gray-100 dark:hover:bg-gray-700'}`}>系统日志</button>
          </div>
        </div>
        <div className="flex gap-2">
          <button onClick={() => exportCSV(filtered, 'request-logs')}
            className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700">
            <Download className="h-4 w-4" />导出
          </button>
          <button onClick={loadLogs} disabled={refreshing}
            className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700 disabled:opacity-50">
            <RefreshCw className={`h-4 w-4 ${refreshing ? 'animate-spin' : ''}`} />刷新
          </button>
        </div>
      </div>

      {view === 'system' ? <SystemLogPanel /> : <>

      {/* 错误横幅：后端不可达/出错时显示，不伪造数据 */}
      {error && (
        <div className="flex items-start gap-2 rounded-lg border border-red-300 bg-red-50 px-4 py-3 text-sm text-red-700 dark:border-red-700 dark:bg-red-900/30 dark:text-red-300">
          <X className="mt-0.5 h-4 w-4 shrink-0" />
          <div>
            <div className="font-medium">日志加载失败</div>
            <div className="text-xs opacity-80">{error}</div>
            <div className="mt-1 text-xs opacity-60">请确认 myapi 网关在运行，且已产生请求日志。</div>
          </div>
        </div>
      )}

      {/* 筛选栏（学 new-api 通用日志 + cc-switch 状态码/列选择） */}
      <div className="flex flex-wrap items-center gap-3 rounded-xl border border-gray-200 bg-white p-4 dark:border-gray-700 dark:bg-gray-800">
        <Filter className="h-4 w-4 text-gray-400" />
        <input value={filterModel} onChange={e => setFilterModel(e.target.value)} placeholder="模型名称..."
          className="w-44 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" />
        <input value={filterProvider} onChange={e => setFilterProvider(e.target.value)} placeholder="渠道..."
          className="w-36 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700" />
        <select value={filterError} onChange={e => setFilterError(e.target.value as any)}
          className="rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
          <option value="all">所有类型</option>
          <option value="success">成功</option>
          <option value="error">错误</option>
        </select>

        {/* 状态码筛选（学 cc-switch STATUS_CODE_OPTIONS） */}
        <div className="relative">
          <button onClick={() => setOpenMenu(openMenu === 'status' ? null : 'status')}
            className="flex items-center gap-1 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
            <ListFilter className="h-3.5 w-3.5" />
            {statusLabel}
            <ChevronDown className="h-3.5 w-3.5" />
          </button>
          {openMenu === 'status' && (
            <>
              <div className="fixed inset-0 z-40" onClick={() => setOpenMenu(null)} />
              <div className="absolute right-0 z-50 mt-1 w-40 rounded-lg border border-gray-200 bg-white py-1 shadow-lg dark:border-gray-600 dark:bg-gray-800">
                <button onClick={() => { setFilterStatus(undefined); setOpenMenu(null) }}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-sm hover:bg-gray-100 dark:hover:bg-gray-700">
                  {filterStatus === undefined ? <Check className="h-3.5 w-3.5" /> : <span className="w-3.5" />}
                  全部状态码
                </button>
                {STATUS_CODE_OPTIONS.map(code => (
                  <button key={code} onClick={() => { setFilterStatus(code); setOpenMenu(null) }}
                    className="flex w-full items-center gap-2 px-3 py-1.5 text-sm hover:bg-gray-100 dark:hover:bg-gray-700">
                    {filterStatus === code ? <Check className="h-3.5 w-3.5" /> : <span className="w-3.5" />}
                    <span className="tabular-nums">{code}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </div>

        {/* 列选择器（学 cc-switch TOGGLEABLE_REQUEST_LOG_COLUMNS） */}
        <div className="relative">
          <button onClick={() => setOpenMenu(openMenu === 'columns' ? null : 'columns')}
            className="flex items-center gap-1 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
            <Columns className="h-3.5 w-3.5" />
            列 {shownToggleable}/{TOGGLEABLE_REQUEST_LOG_COLUMNS.length}
            <ChevronDown className="h-3.5 w-3.5" />
          </button>
          {openMenu === 'columns' && (
            <>
              <div className="fixed inset-0 z-40" onClick={() => setOpenMenu(null)} />
              <div className="absolute right-0 z-50 mt-1 w-44 rounded-lg border border-gray-200 bg-white py-1 shadow-lg dark:border-gray-600 dark:bg-gray-800">
                {TOGGLEABLE_REQUEST_LOG_COLUMNS.map(({ id, label }) => (
                  <button key={id} onClick={() => toggleColumn(id)}
                    className="flex w-full items-center gap-2 px-3 py-1.5 text-sm hover:bg-gray-100 dark:hover:bg-gray-700">
                    {columns.includes(id) ? <Check className="h-3.5 w-3.5" /> : <span className="w-3.5" />}
                    {label}
                  </button>
                ))}
              </div>
            </>
          )}
        </div>

        <select value={limit} onChange={e => setLimit(parseInt(e.target.value))}
          className="rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700">
          <option value={50}>50 条</option>
          <option value={100}>100 条</option>
          <option value={500}>500 条</option>
          <option value={1000}>1000 条</option>
        </select>
        <span className="ml-auto text-xs text-gray-400">显示 {filtered.length} / {logs.length} 条</span>
      </div>

      {/* 日志卡片（学 new-api chart-card：独立卡片 + 内部滚动 + footer 分页） */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <RequestLogTable logs={paginated} loading={loading} columns={columns} scrollHeight={560} />

        {/* footer 分页（学 new-api Pagination floated right，全部靠右） */}
        <div className="flex items-center justify-end gap-3 border-t border-gray-200 px-4 py-2.5 dark:border-gray-700">
          <nav className="flex items-center gap-1">
            <button onClick={() => goToPage(page - 1)} disabled={page === 1}
              className="rounded-md border border-gray-300 px-2 py-1 text-xs text-gray-500 hover:bg-gray-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-gray-600 dark:hover:bg-gray-700">‹</button>
            {visiblePages().map((p, i) => (
              typeof p === 'number' ? (
                <button key={i} onClick={() => goToPage(p)}
                  className={`rounded-md border px-3 py-1 text-xs ${p === page ? 'border-gray-400 bg-gray-100 font-semibold text-gray-900 dark:text-white dark:bg-gray-800/30' : 'border-gray-300 text-gray-800 dark:text-gray-100 hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700'}`}>
                  {p}
                </button>
              ) : (
                <span key={i} className="px-1 text-xs text-gray-400">…</span>
              )
            ))}
            <button onClick={() => goToPage(page + 1)} disabled={page === totalPages}
              className="rounded-md border border-gray-300 px-2 py-1 text-xs text-gray-500 hover:bg-gray-50 disabled:cursor-not-allowed disabled:opacity-50 dark:border-gray-600 dark:hover:bg-gray-700">›</button>
          </nav>
          <div className="flex items-center gap-2 text-xs text-gray-400">
            <span>共 {filtered.length} 条</span>
            <select value={pageSize} onChange={e => { setPageSize(parseInt(e.target.value)); setPage(1) }}
              className="rounded border border-gray-300 px-1 py-0.5 text-xs dark:border-gray-600 dark:bg-gray-700">
              <option value={20}>20 条/页</option>
              <option value={50}>50 条/页</option>
              <option value={100}>100 条/页</option>
            </select>
          </div>
        </div>
      </div>
      </>}
    </div>
  )
}
