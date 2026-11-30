import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { fetchJSON, postJSON, api } from '@/lib/api'

const fetchMock = vi.fn()

function okResponse(payload: unknown) {
  return {
    ok: true,
    status: 200,
    statusText: 'OK',
    json: vi.fn().mockResolvedValue(payload),
  }
}

function failResponse() {
  return {
    ok: false,
    status: 500,
    statusText: 'Internal Server Error',
    json: vi.fn(),
  }
}

describe('lib/api（请求封装）', () => {
  beforeEach(() => {
    fetchMock.mockReset()
    vi.stubGlobal('fetch', fetchMock)
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('fetchJSON 成功：GET 请求并返回解析后的 JSON', async () => {
    const res = okResponse({ ok: true })
    fetchMock.mockResolvedValue(res)
    const result = await fetchJSON<{ ok: boolean }>('/stats/summary')
    expect(result).toEqual({ ok: true })
    expect(res.json).toHaveBeenCalledTimes(1)
    expect(fetchMock).toHaveBeenCalledWith('/stats/summary')
    expect(fetchMock.mock.calls[0]).toHaveLength(1) // 无额外 options
  })

  it('fetchJSON 失败：抛出 "status statusText" 且不解析 body', async () => {
    const res = failResponse()
    fetchMock.mockResolvedValue(res)
    await expect(fetchJSON('/bad')).rejects.toThrow('500 Internal Server Error')
    expect(res.json).not.toHaveBeenCalled()
  })

  it('postJSON 成功：POST + JSON headers + stringify body', async () => {
    const res = okResponse({ ok: true })
    fetchMock.mockResolvedValue(res)
    const result = await postJSON('/api/settings', { key: 'a', value: 'b' })
    expect(result).toEqual({ ok: true })
    expect(fetchMock).toHaveBeenCalledWith('/api/settings', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ key: 'a', value: 'b' }),
    })
    expect(res.json).toHaveBeenCalledTimes(1)
  })

  it('postJSON 失败：抛出 "status statusText"', async () => {
    fetchMock.mockResolvedValue(failResponse())
    await expect(postJSON('/api/reload', {})).rejects.toThrow('500 Internal Server Error')
  })

  const getCases: Array<[string, () => Promise<unknown>, string]> = [
    ['getStats', () => api.getStats(), '/stats/summary'],
    ['getProviderStats', () => api.getProviderStats(), '/stats/providers'],
    ['getRequestLogs 默认 limit=100', () => api.getRequestLogs(), '/api/logs?limit=100'],
    ['getRequestLogs 自定义 limit', () => api.getRequestLogs(5), '/api/logs?limit=5'],
    ['getTrend 默认 hours=24', () => api.getTrend(), '/stats/trend?hours=24'],
    ['getTrend 自定义 hours', () => api.getTrend(72), '/stats/trend?hours=72'],
    ['getDaily 默认 days=371', () => api.getDaily(), '/stats/daily?days=371'],
    ['getDaily 自定义 days', () => api.getDaily(7), '/stats/daily?days=7'],
    ['getSettings', () => api.getSettings(), '/api/settings'],
    ['getSystemStatus', () => api.getSystemStatus(), '/api/system/status'],
    ['getStorageStatus', () => api.getStorageStatus(), '/api/storage/status'],
    ['getErrors 默认 hours=24', () => api.getErrors(), '/stats/errors?hours=24'],
    ['getErrors 自定义 hours', () => api.getErrors(1), '/stats/errors?hours=1'],
    ['getLatency 默认 hours=24', () => api.getLatency(), '/stats/latency?hours=24'],
    ['getLatency 自定义 hours', () => api.getLatency(48), '/stats/latency?hours=48'],
    ['getUpstreamHealth', () => api.getUpstreamHealth(), '/v1/health/upstream'],
    ['exportConfig', () => api.exportConfig(), '/api/config/export'],
  ]

  it.each(getCases)('%s 请求 %s', async (_name, call, url) => {
    fetchMock.mockResolvedValue(okResponse({ ok: true }))
    await call()
    expect(fetchMock).toHaveBeenCalledWith(url)
  })

  it('setSetting：POST 带 key/value', async () => {
    fetchMock.mockResolvedValue(okResponse({ ok: true }))
    await api.setSetting('theme', 'dark')
    expect(fetchMock).toHaveBeenCalledWith('/api/settings', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ key: 'theme', value: 'dark' }),
    })
  })

  it('reload：POST 空对象', async () => {
    fetchMock.mockResolvedValue(okResponse({ ok: true }))
    await api.reload()
    expect(fetchMock).toHaveBeenCalledWith('/api/reload', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: '{}',
    })
  })

  it('callNode：POST 透传任意 payload', async () => {
    const payload = { node: 'n1', args: [1, 2] }
    fetchMock.mockResolvedValue(okResponse({ ok: true }))
    await api.callNode(payload)
    expect(fetchMock).toHaveBeenCalledWith('/api/nodes/call', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload),
    })
  })

  it('api 方法错误向上抛出（经 postJSON 的失败路径）', async () => {
    fetchMock.mockResolvedValue(failResponse())
    await expect(api.setSetting('k', 'v')).rejects.toThrow('500 Internal Server Error')
    await expect(api.reload()).rejects.toThrow('500 Internal Server Error')
    await expect(api.callNode({})).rejects.toThrow('500 Internal Server Error')
  })
})
