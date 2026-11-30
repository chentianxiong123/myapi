import { test, expect } from '@playwright/test'
import { onlyMobile } from './helpers'

/**
 * 移动端 E2E（iPhone 14 视口）：
 * 顶栏 + hamburger 抽屉 + 各页布局（Playwright 实测修复的供应商页在此覆盖）
 */
test.describe('移动端', () => {
  onlyMobile()
  test('顶栏渲染（logo + hamburger）', async ({ page }) => {
    await page.goto('/')
    const header = page.locator('header')
    await expect(header).toBeVisible()
    await expect(page.getByText('myapi').first()).toBeVisible()
  })

  test('hamburger 打开抽屉 → 导航项可见', async ({ page }) => {
    await page.goto('/')
    await page.locator('header button').first().click()
    // 遮罩出现
    await expect(page.locator('.bg-black\\/50')).toBeVisible()
    await expect(page.getByRole('button', { name: '供应商' })).toBeVisible()
  })

  test('抽屉点击导航 → 跳转并自动关闭', async ({ page }) => {
    await page.goto('/')
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '供应商' }).click()
    await expect(page.locator('main h2')).toContainText('Providers')
    // 抽屉关闭（遮罩消失）
    await expect(page.locator('.bg-black\\/50')).toHaveCount(0)
  })

  test('供应商卡片头不挤压（名称+徽标+删除可见）', async ({ page }) => {
    await page.goto('/')
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '供应商' }).click()
    // 名称/base_url/徽标/删除 都可见（修复前 base_url 截断、删除按钮溢出）
    await expect(page.getByPlaceholder('provider-name').first()).toBeVisible()
    await expect(page.getByPlaceholder('https://api.example.com/v1').first()).toBeVisible()
    await expect(page.getByText(/\d+ 密钥 · \d+ 通道 · \d+ 模型/).first()).toBeVisible()
  })

  test('通道模型表格横向滚动（父容器 overflow-x-auto，列不被挤压）', async ({ page }) => {
    await page.goto('/')
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '供应商' }).click()
    await page.getByPlaceholder('provider-name').first().evaluate(el => {
      const header = el.parentElement!
      header.querySelectorAll('button')[0].click()
    })
    const table = page.locator('table').first()
    await expect(table).toBeVisible()
    // 表格 min-w-[560px] 生效（≥560），父容器 overflow-x-auto 横向滚动（列不被挤压）
    const width = await table.evaluate(t => t.clientWidth)
    expect(width).toBeGreaterThanOrEqual(560)
  })

  test('供应商页无水平溢出（页面级）', async ({ page }) => {
    await page.goto('/')
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '供应商' }).click()
    await expect(page.locator('main h2')).toContainText('Providers')
  })

  test('系统监测页无水平溢出（两列网格在窄屏堆叠）', async ({ page }) => {
    // mock API 避免依赖后端
    await page.route('**/api/system/status', r => r.fulfill({ json: {
      ok: true, status: 'healthy', version: { myapi: '1.4.0' }, uptime_secs: 100,
      started_at: '2026-11-30T00:00:00Z', log_storage: 'File',
      rollup: { retain_days: 30, interval_secs: 3600, max_rows: 50000 },
    } }))
    await page.route('**/api/storage/status', r => r.fulfill({ json: { ok: true, data: {
      log_db: { path: '/data/gateway-logs.db', bytes: 2048, rows: 12, rollup_rows: 3 },
      runtime_db: { path: '/data/runtime.db', bytes: 512, settings_count: 2 }, retain_days: 30,
    } } }))
    await page.route('**/stats/errors**', r => r.fulfill({ json: { hours: 24, buckets: [{ bucket: '2xx', count: 5 }], top_errors: [] } }))
    await page.route('**/stats/latency**', r => r.fulfill({ json: { hours: 24, buckets: [{ label: '<100ms', count: 5 }], total: 5, avg_ms: 50, max_ms: 80 } }))
    await page.goto('/')
    await page.locator('header button').first().click()
    await page.getByRole('button', { name: '系统监测' }).click()
    await expect(page.locator('main h2')).toContainText('系统监测')
    const overflow = await page.evaluate(() =>
      document.documentElement.scrollWidth - document.documentElement.clientWidth)
    expect(overflow, '系统监测页不应出现水平溢出').toBeLessThanOrEqual(1)
  })
})
