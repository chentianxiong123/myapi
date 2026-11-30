import { test, expect, Page } from '@playwright/test'

/**
 * 布局溢出检测：用真实浏览器（系统 Chrome）找出「子元素超出父容器」的格子爆出问题。
 * jsdom/vitest 无布局引擎测不了，必须在真浏览器里量 getBoundingClientRect。
 * 这是检测框架 —— 打开每个页面，扫描所有可见元素的 scrollWidth/clientWidth 溢出。
 */

const PAGES = [
  'dashboard', 'status', 'tokens', 'models', 'providers', 'proxypools',
  'mcp', 'routing', 'logs', 'chat', 'sync', 'deploy', 'config',
]

// 在页面内注入：找出横向溢出的元素（内容宽 > 可视宽，且不是有意滚动的容器）
async function findOverflow(page: Page) {
  return await page.evaluate(() => {
    const bad: Array<{ tag: string; cls: string; text: string; scrollW: number; clientW: number }> = []
    const all = document.querySelectorAll('body *')
    for (const el of all) {
      const e = el as HTMLElement
      const style = getComputedStyle(e)
      if (style.display === 'none' || style.visibility === 'hidden' || e.offsetHeight === 0) continue
      // input/textarea 内部文本滚动是正常的，不是布局溢出
      if (e.tagName === 'INPUT' || e.tagName === 'TEXTAREA') continue
      // 跳过有意可横向滚动的容器（overflow-x auto/scroll）
      const ox = style.overflowX
      if (ox === 'auto' || ox === 'scroll') continue
      // truncate（text-overflow: ellipsis）是有意截断，内部宽超出属正常
      if (style.textOverflow === 'ellipsis' && ox === 'hidden') continue
      if (e.scrollWidth > e.clientWidth + 2) {
        bad.push({
          tag: e.tagName.toLowerCase(),
          cls: (e.className || '').toString().slice(0, 80),
          text: (e.textContent || '').trim().slice(0, 30),
          scrollW: e.scrollWidth,
          clientW: e.clientWidth,
        })
      }
    }
    return bad
  })
}

for (const route of PAGES) {
  test(`布局无溢出：${route}`, async ({ page }) => {
    // mock 所有 GET，避免后端未起时报错干扰；用最小合法结构（各页读取字段给空数组/对象）
    await page.route('**/api/**', r => r.fulfill({ json: { ok: true, providers: [], pools: [], tokens: [], routing: {}, logs: [], hosts: [], instances: [], entry: {}, sync: {}, mcp: { tools: [], servers: [] } } }))
    await page.route('**/stats/**', r => r.fulfill({ json: { ok: true, data: [], summary: {}, providers: [], daily: [], trend: [] } }))
    await page.route('**/v1/models', r => r.fulfill({ json: { object: 'list', data: [] } }))
    await page.goto(`http://127.0.0.1:5173/#/${route}`)
    await page.waitForTimeout(300)
    const bad = await findOverflow(page)
    expect(bad, `页面 ${route} 存在横向溢出元素：\n${JSON.stringify(bad, null, 2)}`).toEqual([])
  })
}

// 专门覆盖「精确时段」datetime-local 两输入行（展开日期选择器后检测）
test('精确时段 datetime 行不溢出下拉面板', async ({ page }) => {
  // 不 mock：用真实后端数据渲染 Dashboard，确保「7 天」按钮真实存在
  await page.goto('http://127.0.0.1:5173/#/dashboard')
  await page.waitForTimeout(500)
  // DateRangePicker 只在 Dashboard：触发器是含日历图标 + 范围标签(默认「7 天」)的按钮
  const trigger = page.locator('button:has-text("7 天")').first()
  await expect(trigger).toBeVisible()
  await trigger.click()
  // 面板出现后，量 datetime-local 行的两输入是否撑破父容器
  const row = page.locator('div:has(> input[type="datetime-local"])').first()
  await expect(row).toBeVisible()
  const bad = await row.evaluate(el => ({
    scrollW: el.scrollWidth,
    clientW: el.clientWidth,
    overflow: el.scrollWidth > el.clientWidth + 2,
  }))
  expect(bad.overflow, `精确时段 datetime 行溢出：${JSON.stringify(bad)}`).toBe(false)
})
