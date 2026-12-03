import { useEffect, useState } from 'react'
import {
  Activity, RefreshCw, HeartPulse, Database, Download, RotateCcw,
  Server, ServerOff, Loader2, AlertTriangle, CheckCircle2,
} from 'lucide-react'
import { api } from '@/lib/api'
import { toast } from '@/components/Toast'
import InfoTooltip from '@/components/InfoTooltip'
import type { SystemStatus, StorageStatus, ErrorDistribution, LatencyHistogram, UpdateCheck } from '@/lib/types'

/** 系统监测页：全部真数据（失败显示空/错误，不造假） */
export default function Status() {
  const [hours, setHours] = useState(24)
  const [sys, setSys] = useState<SystemStatus | null>(null)
  const [storage, setStorage] = useState<StorageStatus | null>(null)
  const [errors, setErrors] = useState<ErrorDistribution | null>(null)
  const [latency, setLatency] = useState<LatencyHistogram | null>(null)
  const [upstream, setUpstream] = useState<any[] | null>(null)
  const [busy, setBusy] = useState(false)
  const [probing, setProbing] = useState(false)
  const [errMsg, setErrMsg] = useState('')
  const [update, setUpdate] = useState<{ loading: boolean; result: UpdateCheck | null }>({ loading: false, result: null })
  const [showSys, setShowSys] = useState(true)

  async function load() {
    setBusy(true)
    setErrMsg('')
    try {
      const s = await api.getSettings()
      if (s.ok) setShowSys(s.items.find(i => i.key === 'show_sys_resources')?.value !== 'false')
    } catch { /* 保持默认开 */ }
    const results = await Promise.allSettled([
      api.getSystemStatus(),
      api.getStorageStatus(),
      api.getErrors(hours),
      api.getLatency(hours),
    ])
    const [s, st, er, la] = results
    if (s.status === 'fulfilled' && s.value.ok) setSys(s.value)
    else setSys(null)
    if (st.status === 'fulfilled' && st.value.ok && st.value.data) setStorage(st.value.data)
    else setStorage(null)
    if (er.status === 'fulfilled' && !('error' in er.value)) setErrors(er.value)
    else setErrors(null)
    if (la.status === 'fulfilled' && !('error' in la.value)) setLatency(la.value)
    else setLatency(null)
    const failed = results.filter(r => r.status === 'rejected').length
    if (failed) setErrMsg(`${failed} 项数据加载失败（未展示假数据）`)
    setBusy(false)
  }

  useEffect(() => { load() }, [hours])

  async function checkUpdate() {
    setUpdate(prev => ({ ...prev, loading: true }))
    try {
      const res = await api.checkUpdate()
      setUpdate({ loading: false, result: res })
    } catch {
      setUpdate({ loading: false, result: { ok: false, error: '检测失败' } })
    }
  }

  async function probeUpstream() {
    setProbing(true)
    try {
      const data: any = await api.getUpstreamHealth()
      setUpstream(data.data || [])
      toast('上游探测完成（手动触发）')
    } catch (e) {
      setUpstream([])
      toast('探测失败：' + (e instanceof Error ? e.message : String(e)))
    } finally { setProbing(false) }
  }

  async function doReload() {
    setBusy(true)
    try {
      const r = await api.reload()
      if (!r.ok) throw new Error(r.msg)
      toast(r.msg)
      await load()
    } catch (e) {
      toast('重载失败：' + (e instanceof Error ? e.message : String(e)))
    } finally { setBusy(false) }
  }

  async function doExport() {
    try {
      const data = await api.exportConfig()
      const blob = new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' })
      const url = URL.createObjectURL(blob)
      const a = document.createElement('a')
      a.href = url
      a.download = `myapi-config-${new Date().toISOString().slice(0, 10)}.json`
      a.click()
      URL.revokeObjectURL(url)
      toast('已导出 YAML + 运行时配置')
    } catch (e) {
      toast('导出失败：' + (e instanceof Error ? e.message : String(e)))
    }
  }

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      <div className="sticky top-0 z-20 flex items-center justify-between border-b border-gray-200/60 bg-gray-50 py-3 dark:border-gray-700/60 dark:bg-gray-900">
        <h2 className="flex items-center gap-2 text-lg font-semibold">
          <Activity className="h-5 w-5" />系统监测
        </h2>
        <div className="flex gap-2">
          <select value={hours} onChange={e => setHours(Number(e.target.value))}
            className="rounded-lg border border-gray-300 px-2 py-1.5 text-xs dark:border-gray-600 dark:bg-gray-700">
            <option value={1}>近 1 小时</option>
            <option value={24}>近 24 小时</option>
            <option value={168}>近 7 天</option>
          </select>
          <button onClick={load} disabled={busy}
            className="flex items-center gap-1 rounded-lg border border-gray-300 px-3 py-1.5 text-xs hover:bg-gray-50 disabled:opacity-50 dark:border-gray-600 dark:hover:bg-gray-700">
            {busy ? <Loader2 className="h-3 w-3 animate-spin" /> : <RefreshCw className="h-3 w-3" />}刷新
          </button>
        </div>
      </div>

      {errMsg && (
        <div className="flex items-center gap-2 rounded-lg border border-amber-300 bg-amber-50 px-4 py-2 text-sm text-amber-700 dark:border-amber-700 dark:bg-amber-900/20 dark:text-amber-300">
          <AlertTriangle className="h-4 w-4" />{errMsg}
        </div>
      )}

      {/* 系统状态 */}
      <Card title="进程状态" icon={HeartPulse}>
        {sys ? (
          <div className="grid grid-cols-2 gap-3 text-sm md:grid-cols-4">
            <Kv k="状态" v={<span className="flex items-center gap-1 text-green-600"><CheckCircle2 className="h-3 w-3" />{sys.status}</span>} />
            <Kv k="运行时间" v={formatUptime(sys.uptime_secs)} />
            <Kv k="启动于" v={formatDateTime(sys.started_at)} />
            <Kv k="版本" v={String(sys.version?.myapi ?? '-')} />
            {showSys && (
              <>
                <Kv k="CPU" v={`${Math.round(sys.cpu_percent ?? 0)}%`} />
                <Kv k="内存" v={`${(sys.mem_rss_mb ?? 0).toFixed(1)} MB`} />
              </>
            )}
          </div>
        ) : <Empty />}
      </Card>

      {/* 关于与升级 */}
      <Card title="关于与升级" icon={Download}
        action={<button onClick={checkUpdate} disabled={update.loading}
          className="flex items-center gap-1 rounded-lg bg-gray-900 px-3 py-1.5 text-xs text-white bg-gray-900 disabled:opacity-50">
          {update.loading ? <Loader2 className="h-3 w-3 animate-spin" /> : <Download className="h-3 w-3" />}
          检查更新
        </button>}>
        <div className="space-y-2">
          <div className="grid grid-cols-2 gap-3 text-sm md:grid-cols-4">
            <Kv k="版本" v={update.result?.current || '—'} />
            <Kv k="服务" v="myapi 网关（cpa-sync）" />
          </div>
          {update.result && (
            <div className="rounded-lg border border-gray-200 px-3 py-2 text-xs dark:border-gray-700">
              {update.result.ok === false
                ? <span className="text-red-500">{update.result.error}</span>
                : update.result.enabled === false
                  ? <span className="text-gray-400">已关闭检查更新（配置页可开启）</span>
                  : update.result.configured === false
                    ? <span className="text-gray-400">未配置检测地址：配置页「更新检测地址」填 GitHub Releases API 或返回 version 的 JSON</span>
                    : update.result.has_update
                      ? <span className="text-teal-600">发现新版本 <b>{update.result.latest}</b>（当前 {update.result.current}）
                        {update.result.update_url && <a className="ml-2 underline" href={update.result.update_url} target="_blank" rel="noreferrer">查看</a>}
                      </span>
                      : <span className="text-green-600">已是最新版本（{update.result.current}）</span>}
            </div>
          )}
        </div>
      </Card>

      {/* 上游健康（手动探测，不自动打真实上游） */}
      <Card title="上游通道健康" icon={Server}
        action={<button onClick={probeUpstream} disabled={probing}
          className="flex items-center gap-1 rounded-lg bg-gray-900 px-3 py-1.5 text-xs text-white bg-gray-900 disabled:opacity-50">
          {probing ? <Loader2 className="h-3 w-3 animate-spin" /> : <HeartPulse className="h-3 w-3" />}
          手动探测
        </button>}>
        {upstream === null ? <Empty text="未探测（点击「手动探测」才发起真实上游请求）" /> :
          upstream.length === 0 ? <Empty text="无启用的上游通道" /> : (
            <div className="space-y-1">
              {upstream.map((u, i) => (
                <div key={i} className="flex items-center justify-between rounded-lg border border-gray-200 px-3 py-2 text-xs dark:border-gray-700">
                  <span className="flex items-center gap-2">
                    {u.live ? <Server className="h-3.5 w-3.5 text-green-600" /> : <ServerOff className="h-3.5 w-3.5 text-red-500" />}
                    <span className="font-medium">{u.provider} / {u.channel}</span>
                  </span>
                  <span className="text-gray-500">HTTP {u.status_code || '-'} · {u.latency_ms}ms · {u.status}</span>
                </div>
              ))}
            </div>
          )}
      </Card>

      {/* 库状态 */}
      <Card title="数据库状态" icon={Database}>
        {storage ? (
          <div className="grid grid-cols-2 gap-3 text-sm md:grid-cols-4">
            <Kv k="日志库" v={storage.log_db.path} />
            <Kv k="日志库大小" v={formatBytes(storage.log_db.bytes)} />
            <Kv k="明细行数" v={formatCount(storage.log_db.rows)} />
            <Kv k="日聚合行数" v={formatCount(storage.log_db.rollup_rows)} />
            <Kv k="运行时库" v={storage.runtime_db.path} />
            <Kv k="运行时库大小" v={formatBytes(storage.runtime_db.bytes)} />
            <Kv k="运行时项数" v={formatCount(storage.runtime_db.settings_count)} />
            <Kv k="保留天数" v={`${storage.retain_days}天`} />
            {sys && (
              <>
                <Kv k="存储形态" v={sys.log_storage} />
                <Kv k="聚合间隔" v={formatSecsReadable(sys.rollup.interval_secs)} />
                <Kv k="单次上限" v={formatCount(sys.rollup.max_rows)} />
              </>
            )}
          </div>
        ) : <Empty />}
      </Card>

      {/* 错误分布 + 延迟直方图 */}
      <div className="grid gap-4 md:grid-cols-2">
        <Card title={`错误分布（近 ${hours}h）`} icon={AlertTriangle}>
          {errors && errors.buckets.length ? (
            <div className="space-y-1">
              {errors.buckets.map(b => (
                <div key={b.bucket} className="flex items-center gap-2 text-xs">
                  <span className="w-12 font-mono">{b.bucket}</span>
                  <div className="h-2 flex-1 rounded bg-gray-100 dark:bg-gray-700">
                    <div className="h-2 rounded bg-gray-800"
                      style={{ width: `${Math.min(100, b.count / Math.max(1, Math.max(...errors.buckets.map(x => x.count))) * 100)}%` }} />
                  </div>
                  <span className="w-12 text-right">{b.count}</span>
                </div>
              ))}
              {errors.top_errors.length > 0 && (
                <div className="mt-3 border-t border-gray-200 pt-2 dark:border-gray-700">
                  <div className="mb-1 text-[10px] text-gray-400">Top 错误</div>
                  {errors.top_errors.slice(0, 5).map((e, i) => (
                    <div key={i} className="truncate text-[11px] text-gray-500">{e.count}× {e.error}</div>
                  ))}
                </div>
              )}
            </div>
          ) : <Empty text="无数据" />}
        </Card>

        <Card title={`延迟直方图（近 ${hours}h）`} icon={Activity}>
          {latency && latency.total > 0 ? (
            <div>
              <div className="mb-2 flex gap-4 text-xs text-gray-500">
                <span>共 {latency.total} 次</span><span>均值 {latency.avg_ms}ms</span><span>峰值 {latency.max_ms}ms</span>
              </div>
              <div className="flex h-24 items-end gap-1">
                {latency.buckets.map(b => (
                  <div key={b.label} className="flex flex-1 flex-col items-center gap-1">
                    <div className="w-full rounded-t bg-gray-800" style={{
                      height: `${Math.max(2, b.count / Math.max(1, Math.max(...latency.buckets.map(x => x.count))) * 80)}px`,
                    }} title={`${b.count}`} />
                    <span className="text-[9px] text-gray-400">{b.label}</span>
                  </div>
                ))}
              </div>
            </div>
          ) : <Empty text="无数据" />}
        </Card>
      </div>

      {/* 运维操作 */}
      <Card title="运维操作" icon={RotateCcw}>
        <div className="flex flex-wrap gap-2">
          <button onClick={doReload} disabled={busy}
            className="flex items-center gap-1 rounded-lg border border-gray-300 px-3 py-2 text-xs hover:bg-gray-50 disabled:opacity-50 dark:border-gray-600 dark:hover:bg-gray-700">
            <RotateCcw className="h-3 w-3" />重载配置（不重启进程）<InfoTooltip text="热重载不杀进程；周期任务间隔变更需下次启动生效。上游探测仅在点击时手动发起，不自动打真实上游。" />
          </button>
          <button onClick={doExport}
            className="flex items-center gap-1 rounded-lg border border-gray-300 px-3 py-2 text-xs hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700">
            <Download className="h-3 w-3" />导出配置（YAML + DB）
          </button>
        </div>
      </Card>
    </div>
  )
}

function Card({ title, icon: Icon, action, children }: {
  title: string; icon: any; action?: React.ReactNode; children: React.ReactNode
}) {
  return (
    <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
      <div className="mb-4 flex items-center justify-between">
        <h3 className="flex items-center gap-2 text-sm font-semibold"><Icon className="h-4 w-4" />{title}</h3>
        {action}
      </div>
      {children}
    </div>
  )
}

function Kv({ k, v }: { k: string; v: React.ReactNode }) {
  return (
    <div>
      <div className="text-xs text-gray-400">{k}</div>
      <div className="truncate font-medium">{v}</div>
    </div>
  )
}

function Empty({ text = '未加载到数据（不展示假数据）' }: { text?: string }) {
  return <div className="text-xs text-gray-400">{text}</div>
}

function formatUptime(secs: number): string {
  if (secs < 60) return `${secs}s`
  if (secs < 3600) return `${Math.floor(secs / 60)}m ${secs % 60}s`
  const h = Math.floor(secs / 3600)
  return `${h}h ${Math.floor((secs % 3600) / 60)}m`
}

/** ISO 时间 → 本地「月-日 时:分」 */
function formatDateTime(iso: string): string {
  const d = new Date(iso)
  if (isNaN(d.getTime())) return iso
  const mm = String(d.getMonth() + 1).padStart(2, '0')
  const dd = String(d.getDate()).padStart(2, '0')
  const hh = String(d.getHours()).padStart(2, '0')
  const mi = String(d.getMinutes()).padStart(2, '0')
  return `${mm}-${dd} ${hh}:${mi}`
}

/** 秒 → 人类可读（1小时 / 30分钟 / 60秒） */
function formatSecsReadable(secs: number): string {
  if (secs >= 3600 && secs % 3600 === 0) return `${secs / 3600}小时`
  if (secs >= 60 && secs % 60 === 0) return `${secs / 60}分钟`
  return `${secs}秒`
}

/** 数字 → 人类可读（5万 / 3千 / 999） */
function formatCount(n: number): string {
  if (n >= 10000) return `${Math.round(n / 10000)}万`
  if (n >= 1000) return `${Math.round(n / 1000)}千`
  return String(n)
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  return `${(n / 1024 / 1024).toFixed(1)} MB`
}
