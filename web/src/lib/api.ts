import type { StatsSummary, ProviderStat, RequestLog, TrendPoint, DailyPoint, RuntimeSetting, SystemStatus, StorageStatus, ErrorDistribution, LatencyHistogram, UpdateCheck } from './types'

const BASE = ''

export async function fetchJSON<T>(path: string): Promise<T> {
  const res = await fetch(`${BASE}${path}`)
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`)
  return res.json()
}

export async function postJSON<T>(path: string, body: unknown): Promise<T> {
  const res = await fetch(`${BASE}${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  if (!res.ok) throw new Error(`${res.status} ${res.statusText}`)
  return res.json()
}

export const api = {
  getStats: () => fetchJSON<StatsSummary>('/stats/summary'),
  getProviderStats: () => fetchJSON<ProviderStat[]>('/stats/providers'),
  getRequestLogs: (limit = 100) => fetchJSON<RequestLog[]>(`/api/logs?limit=${limit}`),
  getTrend: (hours = 24) => fetchJSON<TrendPoint[]>(`/stats/trend?hours=${hours}`),
  getDaily: (days = 371) => fetchJSON<DailyPoint[]>(`/stats/daily?days=${days}`),
  getSettings: () => fetchJSON<{ ok: boolean; items: RuntimeSetting[] }>('/api/settings'),
  setSetting: (key: string, value: string) => postJSON<{ ok: boolean; error?: string }>('/api/settings', { key, value }),
  // 恢复默认设置：清空运行时配置 → 全部回落到默认值
  resetSettings: () => postJSON<{ ok: boolean; cleared?: number; error?: string }>('/api/settings/reset', {}),
  // 检测升级（可关闭；地址空=不检测）
  checkUpdate: () => fetchJSON<UpdateCheck>('/api/update/check'),
  getSystemStatus: () => fetchJSON<SystemStatus>('/api/system/status'),
  getStorageStatus: () => fetchJSON<{ ok: boolean; data?: StorageStatus; error?: string }>('/api/storage/status'),
  getErrors: (hours = 24) => fetchJSON<ErrorDistribution>(`/stats/errors?hours=${hours}`),
  getLatency: (hours = 24) => fetchJSON<LatencyHistogram>(`/stats/latency?hours=${hours}`),
  getUpstreamHealth: () => fetchJSON<unknown>('/v1/health/upstream'),
  reload: () => postJSON<{ ok: boolean; yaml: boolean; settings: boolean; logs: boolean; msg: string }>('/api/reload', {}),
  exportConfig: () => fetchJSON<unknown>('/api/config/export'),
  callNode: (payload: unknown) => postJSON<unknown>('/api/nodes/call', payload),
}
