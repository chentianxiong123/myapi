import { CheckCircle, XCircle, Layers, Database, Zap, Activity } from 'lucide-react'
import type { RequestLog } from '@/lib/types'
import type { RequestLogColumnId } from '@/lib/requestLogColumns'

interface Props {
  logs: RequestLog[]
  loading: boolean
  /** 要显示的列（按表格顺序）；不传按默认列 */
  columns?: RequestLogColumnId[]
  /** 点击行（打开详情） */
  onRowClick?: (log: RequestLog) => void
  /** 内部滚动最大高度（学 new-api 卡片内部滚动） */
  scrollHeight?: number
}

// 学 new-api getColorByElapsedTime：耗时颜色分级（首字/耗时共用）
function elapsedColor(ms: number): string {
  if (ms <= 0) return 'text-gray-400'
  if (ms < 1000) return 'text-green-600'
  if (ms < 3000) return 'text-yellow-700'
  if (ms < 5000) return 'text-yellow-600'
  if (ms < 10000) return 'text-gray-900 dark:text-white'
  return 'text-red-600'
}

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`
  return n.toString()
}

// 学 new-api timestamp2string：YYYY-MM-DD HH:mm:ss
function formatTime(ts: string): string {
  const d = new Date(ts)
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}:${String(d.getSeconds()).padStart(2, '0')}`
}

const DEFAULT_COLUMNS: RequestLogColumnId[] = [
  'time', 'app', 'provider', 'model', 'input', 'output',
  'cache_read', 'speed', 'ttft',
]

/** new-api 风格请求日志表格（统一 Dashboard tab + Logs 页，列可配置） */
export default function RequestLogTable({ logs, loading, columns = DEFAULT_COLUMNS, onRowClick, scrollHeight }: Props) {
  return (
    <div className="overflow-x-auto rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
      <div className="overflow-y-auto" style={scrollHeight ? { maxHeight: scrollHeight } : undefined}>
      <table className="w-full text-left text-sm">
        <thead>
          <tr className="border-b border-gray-200 dark:border-gray-700">
            {columns.map((id) => (
              <th key={id} className="whitespace-nowrap px-3 py-3 font-medium text-gray-500 dark:text-gray-400">
                {COLUMN_LABELS[id]}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {loading ? (
            <tr><td colSpan={columns.length} className="px-4 py-8 text-center text-gray-400">加载中…</td></tr>
          ) : logs.length === 0 ? (
            <tr><td colSpan={columns.length} className="px-4 py-8 text-center text-gray-400">没有日志</td></tr>
          ) : logs.map((log, i) => (
            <tr
              key={i}
              onClick={() => onRowClick?.(log)}
              className={`border-b border-gray-100 hover:bg-gray-50 dark:border-gray-800 dark:hover:bg-gray-700/50 ${onRowClick ? 'cursor-pointer' : ''}`}
            >
              {columns.map((id) => (
                <td key={id} className="whitespace-nowrap px-3 py-2">
                  {renderCell(id, log)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      </div>
    </div>
  )
}

const COLUMN_LABELS: Record<RequestLogColumnId, string> = {
  time: '时间',
  app: '应用',
  key_name: '使用者',
  provider: 'Provider',
  model: '模型',
  request_model: '请求模型',
  stream: '流',
  input: '输入',
  output: '输出',
  cache_read: '缓存命中',
  cache_write: '缓存写入',
  hit_rate: '命中率',
  speed: '速度',
  ttft: '首字',
  duration: '总耗时',
  status_code: '状态码',
}

function renderCell(id: RequestLogColumnId, log: RequestLog) {
  switch (id) {
    case 'time':
      return (
        <div>
          <div className="font-mono text-xs text-gray-500">{formatTime(log.timestamp)}</div>
          <div className="mt-0.5">
            {log.error ? (
              <span className="rounded bg-red-100 px-1 text-[9px] text-red-600 dark:bg-red-900/30">错误</span>
            ) : (
              <span className="rounded bg-gray-100 px-1 text-[9px] text-gray-900 dark:text-white dark:bg-gray-800/30">消耗</span>
            )}
          </div>
        </div>
      )
    case 'app':
      return (
        <div className="flex items-center gap-1.5">
          <span className="flex h-4 w-4 items-center justify-center rounded-full bg-red-100 text-[9px] font-bold text-red-600 dark:bg-red-900/30">
            {log.app_type.slice(0, 1).toUpperCase()}
          </span>
          <span className="text-xs">{log.app_type}</span>
        </div>
      )
    case 'key_name': {
      const isFriend = !!log.key_name?.includes('好友')
      return (
        <div className="flex items-center gap-1">
          <span className="flex h-4 w-4 items-center justify-center rounded-full bg-gray-100 text-[9px] font-bold text-gray-900 dark:text-white dark:bg-gray-800/30">
            {!log.key_name ? '?' : isFriend ? '友' : '主'}
          </span>
          <span className={`text-xs ${isFriend ? 'text-gray-900 dark:text-white' : 'text-gray-500'}`}>{log.key_name || '未知'}</span>
        </div>
      )
    }
    case 'provider':
      // 后端只返回 provider 字符串，没有 channel 编号；缺失时显示 —，不编造 #8
      return (
        <div className="font-mono text-xs text-teal-600">{log.provider || '—'}</div>
      )
    case 'model':
      return (
        <div>
          <div className="flex items-center gap-1.5">
            <Layers className="h-3.5 w-3.5 text-sky-600" />
            <span className="font-mono text-xs text-sky-600">{log.model}</span>
            {log.is_stream && (
              <span className="rounded bg-sky-100 px-1 text-[9px] text-sky-700 dark:bg-sky-900/30">流</span>
            )}
          </div>
          {log.request_model && log.request_model !== log.model && (
            <div className="mt-0.5 text-[10px] text-sky-400">请求 {log.request_model}</div>
          )}
          {log.session_id && (
            <div className="mt-0.5 text-[10px] text-sky-400">会话 {log.session_id.slice(0, 10)}</div>
          )}
        </div>
      )
    case 'request_model':
      return (
        <span className="rounded px-1.5 py-0.5 text-[10px] font-medium bg-gray-100 text-gray-500 dark:bg-gray-700">
          {log.request_model || '—'}
        </span>
      )
    case 'stream':
      return (
        <div>
          {log.is_stream ? (
            <div className="flex items-center gap-1">
              <Zap className="h-3 w-3 text-gray-900 dark:text-white" />
              <span className="rounded bg-gray-100 px-1 text-[9px] text-gray-900 dark:text-white dark:bg-gray-800/30">流</span>
            </div>
          ) : (
            <span className="rounded bg-gray-100 px-1 text-[9px] text-gray-500 dark:bg-gray-700">—</span>
          )}
        </div>
      )
    case 'input':
      return <span className="font-mono text-xs text-emerald-600">{formatTokens(log.fresh_input_tokens)}</span>
    case 'output':
      return <span className="font-mono text-xs text-cyan-600">{formatTokens(log.output_tokens)}</span>
    case 'cache_read':
      return (
        <div className="font-mono text-xs">
          <div className="flex items-center gap-1">
            <Database className="h-3 w-3 text-indigo-600" />
            <span className="text-indigo-600">{formatTokens(log.cache_read_tokens)}</span>
          </div>
          <div className="mt-0.5 text-[10px] text-indigo-400">写 {formatTokens(log.cache_creation_tokens)}</div>
        </div>
      )
    case 'cache_write':
      return <span className="font-mono text-xs text-gray-900 dark:text-white">{formatTokens(log.cache_creation_tokens)}</span>
    case 'hit_rate':
      return <span className="font-mono text-xs">{log.cache_hit_rate.toFixed(1)}%</span>
    case 'speed':
      return <span className="font-mono text-xs text-green-600">{log.output_speed_tps.toFixed(0)} t/s</span>
    case 'ttft':
      return (
        <div className={`font-mono text-xs ${elapsedColor(log.ttft_ms)}`}>
          {log.ttft_ms > 0 ? `${(log.ttft_ms / 1000).toFixed(1)}s` : '不适用'}
        </div>
      )
    case 'duration':
      return (
        <div className={`font-mono text-xs ${elapsedColor(log.latency_ms)}`}>
          {log.duration_s.toFixed(1)}s{log.is_stream && <span className="ml-1 rounded bg-gray-100 px-1 text-[9px] text-gray-900 dark:text-white dark:bg-gray-800/30">Stream</span>}
        </div>
      )
    case 'status_code':
      return (
        log.error ? (
          <span className="flex items-center gap-1 text-red-500">
            <XCircle className="h-3.5 w-3.5" />
            <span className="text-xs">{log.status_code}</span>
          </span>
        ) : (
          <span className="flex items-center gap-1 text-green-500">
            <CheckCircle className="h-3.5 w-3.5" />
            <span className="text-xs">{log.status_code}</span>
          </span>
        )
      )
  }
}
