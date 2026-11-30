import { test, expect } from '@playwright/test'
import { navTo } from './helpers'

/** 按 viewport 导航到 Status 页（mobile 走 hamburger，desktop 走 aside） */
async function goStatus(page: import('@playwright/test').Page) {
  await page.goto('/')
  if ((page.viewportSize()?.width ?? 999) < 768) {
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '系统监测' }).click()
  } else {
    await navTo(page, '系统监测')
  }
  await expect(page.locator('main h2')).toContainText('系统监测')
}

/**
 * Status 页 E2E（desktop + mobile 两尺寸）
 * 用 page.route mock API 真数据形状（不依赖后端启动，测 UI 渲染/交互/响应式）
 */
const sys = {
  ok: true, status: 'healthy', version: { myapi: '1.4.0', agent_sync: '1.0.0' },
  uptime_secs: 3725, started_at: '2026-11-29T16:00:00Z', log_storage: 'File',
  rollup: { retain_days: 30, interval_secs: 3600, max_rows: 50000 },
}
const storage = {
  ok: true, data: {
    log_db: { path: '/data/gateway-logs.db', bytes: 2048, rows: 12, rollup_rows: 3 },
    runtime_db: { path: '/data/runtime.db', bytes: 512, settings_count: 2 },
    retain_days: 30,
  },
}
const errors = {
  hours: 24,
  buckets: [{ bucket: '2xx', count: 10 }, { bucket: '4xx', count: 1 }, { bucket: '5xx', count: 2 }],
  top_errors: [{ error: 'mock upstream 500', count: 2 }],
}
const latency = {
  hours: 24, total: 13, avg_ms: 250, max_ms: 1200,
  buckets: [
    { label: '<100ms', count: 3 }, { label: '100-500ms', count: 7 }, { label: '500ms-1s', count: 1 },
    { label: '1-3s', count: 2 }, { label: '3-10s', count: 0 }, { label: '>=10s', count: 0 },
  ],
}
const upstream = {
  object: 'list',
  data: [
    { provider: 'mock-provider', channel: 'mock-ipv4', live: true, status: 'healthy', status_code: 200, latency_ms: 30, error: '' },
    { provider: 'backup', channel: 'ch-2', live: false, status: 'unreachable', status_code: 0, latency_ms: 5000, error: 'timeout' },
  ],
}

async function mockApis(page: import('@playwright/test').Page) {
  await page.route('**/api/system/status', r => r.fulfill({ json: sys }))
  await page.route('**/api/storage/status', r => r.fulfill({ json: storage }))
  await page.route('**/stats/errors**', r => r.fulfill({ json: errors }))
  await page.route('**/stats/latency**', r => r.fulfill({ json: latency }))
  await page.route('**/v1/health/upstream', r => r.fulfill({ json: upstream }))
  await page.route('**/api/reload', r => r.fulfill({ json: { ok: true, yaml: true, settings: true, logs: true, msg: '配置已重新读取（网关配置与运行时参数已刷新）' } }))
  await page.route('**/api/config/export', r => r.fulfill({ json: { ok: true, exported_at: '2026-11-30T00:00:00Z', gateway_yaml: {}, runtime_settings: [] } }))
}

test.describe('Status 页 E2E', () => {
  test('系统状态真数据 + 图表 + 手动探测', async ({ page }) => {
    await mockApis(page)
    await goStatus(page)
    await expect(page.getByText('healthy').first()).toBeVisible()
    await expect(page.getByText(/1\.4\.0/)).toBeVisible()
    await expect(page.getByText('12').first()).toBeVisible() // 日志行数
    await expect(page.getByText(/共 13 次/)).toBeVisible()
    await expect(page.getByText(/均值 250ms/)).toBeVisible()
    // 上游探测：初始不显示通道，点击后显示
    await expect(page.getByText('mock-provider / mock-ipv4')).toHaveCount(0)
    await page.getByRole('button', { name: /手动探测/ }).click()
    await expect(page.getByText('mock-provider / mock-ipv4')).toBeVisible()
    await expect(page.getByText('backup / ch-2')).toBeVisible()
  })

  test('重载按钮反馈', async ({ page }) => {
    await mockApis(page)
    await goStatus(page)
    await page.getByRole('button', { name: /重载配置/ }).click()
    await expect(page.getByText(/配置已重新读取/)).toBeVisible()
  })

  test('两尺寸：Status 页无水平溢出', async ({ page }) => {
    await mockApis(page)
    await goStatus(page)
    const overflow = await page.evaluate(() =>
      document.documentElement.scrollWidth - document.documentElement.clientWidth)
    expect(overflow, '页面不应出现水平溢出').toBeLessThanOrEqual(1)
  })

  test('两尺寸：API 失败时显示空态，不造假', async ({ page }) => {
    await page.route('**/api/system/status', r => r.fulfill({ json: { ok: false } }))
    await page.route('**/api/storage/status', r => r.fulfill({ json: { ok: false, error: 'down' } }))
    await page.route('**/stats/errors**', r => r.fulfill({ json: { error: { message: 'no data' } } }))
    await page.route('**/stats/latency**', r => r.fulfill({ json: { error: { message: 'no data' } } }))
    await page.goto('/')
    if ((page.viewportSize()?.width ?? 999) < 768) {
      await page.locator('header button').first().click()
      await page.getByRole('button', { name: '系统监测' }).click()
    } else {
      await navTo(page, '系统监测')
    }
    await expect(page.getByText(/未加载到数据|无数据/).first()).toBeVisible()
    await expect(page.getByText('healthy')).toHaveCount(0)
  })
})
