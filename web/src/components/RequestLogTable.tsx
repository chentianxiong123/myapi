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

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`
  return n.toString()
}

// 时序列颜色分级（学 new-api getFirstResponseTimeColor / getResponseTimeColor）
type TimingVariant = 'ok' | 'warn' | 'slow' | 'bad' | 'none'
const TIMING_TEXT: Record<TimingVariant, string> = {
  ok: 'text-green-600', warn: 'text-yellow-700', slow: 'text-orange-600',
  bad: 'text-red-600', none: 'text-gray-400',
}
const TIMING_BAR: Record<TimingVariant, string> = {
  ok: 'bg-green-500', warn: 'bg-yellow-500', slow: 'bg-orange-500',
  bad: 'bg-red-500', none: 'bg-gray-300',
}
function timingVariant(ms: number): TimingVariant {
  if (ms <= 0) return 'none'
  const s = ms / 1000
  if (s < 1) return 'ok'
  if (s < 3) return 'warn'
  if (s < 5) return 'slow'
  return 'bad'
}

// 学 new-api timestamp2string：YYYY-MM-DD HH:mm:ss
function formatTime(ts: string): string {
  const d = new Date(ts)
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}:${String(d.getSeconds()).padStart(2, '0')}`
}

const DEFAULT_COLUMNS: RequestLogColumnId[] = [
  'time', 'provider', 'model', 'tokens', 'timing', 'speed',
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
  key_name: '使用者',
  provider: 'Provider',
  model: '模型',
  request_model: '请求链',
  tokens: '用量',
  timing: '时序',
  speed: '速度',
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
            ) : log.is_stream ? (
              <span className="rounded bg-sky-100 px-1 text-[9px] text-sky-700 dark:bg-sky-900/30">流</span>
            ) : (
              <span className="rounded bg-green-100 px-1 text-[9px] text-green-700 dark:bg-green-900/30">完成</span>
            )}
          </div>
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
          </div>
          {log.request_model && log.request_model !== log.model && (
            <div className="mt-0.5 text-[10px] text-sky-400">请求 {log.request_model}</div>
          )}
          {log.session_id && (
            <div className="mt-0.5 text-[10px] text-sky-400">会话 {log.session_id.slice(0, 10)}</div>
          )}
        </div>
      )
    case 'tokens':
      // 学 new-api Tokens 列：多项要素带中文标签（总输入 / 输出 / 缓存读）
      const freshInput = log.fresh_input_tokens || 0
      const outputTokens = log.output_tokens || 0
      const cacheReadTokens = log.cache_read_tokens || 0
      const totalInput = freshInput + cacheReadTokens
      if (totalInput === 0 && outputTokens === 0) {
        return <span className="font-mono text-xs text-gray-500">-</span>
      }
      return (
        <div className="flex flex-col gap-0.5 font-mono text-xs">
          <div className="flex items-baseline gap-1.5">
            <span className="text-gray-500">总</span>
            <span className="font-medium tabular-nums">{totalInput.toLocaleString()}</span>
          </div>
          <div className="flex items-baseline gap-1.5">
            <span className="text-gray-500">输出</span>
            <span className="font-medium tabular-nums">{outputTokens.toLocaleString()}</span>
          </div>
          {cacheReadTokens > 0 && (
            <div className="flex items-baseline gap-1.5">
              <span className="text-gray-500">缓存↓</span>
              <span className="tabular-nums text-indigo-600">{cacheReadTokens.toLocaleString()}</span>
            </div>
          )}
        </div>
      )
    case 'request_model':
      return (
        <span className="rounded px-1.5 py-0.5 text-[10px] font-medium bg-gray-100 text-gray-500 dark:bg-gray-700">
          {log.request_model || '—'}
        </span>
      )
    case 'speed':
      return <span className="font-mono text-xs text-green-600">{log.output_speed_tps.toFixed(0)} t/s</span>
    case 'timing':
      // 学 new-api TimingMetricsCell：左侧颜色条（首字段+完成段）+ 首字/完成 两行标签
      const showFirstToken = !!log.is_stream && log.ttft_ms > 0
      const firstVariant = timingVariant(log.ttft_ms)
      const totalVariant = timingVariant(log.latency_ms)
      return (
        <div className="flex items-stretch gap-2">
          <span aria-hidden className="flex w-1 shrink-0 flex-col overflow-hidden rounded-full">
            {showFirstToken ? (
              <>
                <span className={`flex-1 ${TIMING_BAR[firstVariant]}`} />
                <span className={`flex-1 ${TIMING_BAR[totalVariant]}`} />
              </>
            ) : (
              <span className={`flex-1 ${TIMING_BAR[totalVariant]}`} />
            )}
          </span>
          <div className="flex min-h-8 min-w-0 flex-col justify-center gap-0.5 text-xs leading-tight">
            {showFirstToken && (
              <div className="flex items-baseline gap-1.5">
                <span className="shrink-0 text-gray-500">首字</span>
                <span className={`tabular-nums ${TIMING_TEXT[firstVariant]}`}>
                  {(log.ttft_ms / 1000).toFixed(1)}s
                </span>
              </div>
            )}
            <div className="flex items-baseline gap-1.5">
              <span className="shrink-0 text-gray-500">完成</span>
              <span className={`tabular-nums ${TIMING_TEXT[totalVariant]}`}>
                {log.duration_s.toFixed(1)}s
              </span>
            </div>
          </div>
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
