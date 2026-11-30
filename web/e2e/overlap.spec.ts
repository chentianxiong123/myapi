import { test, expect, Page } from '@playwright/test'
import { check_page } from 'overflowlint/playwright'

/**
 * 文字/元素重叠检测 —— 用现成工具 overflowlint（不造轮子）。
 *
 * overflowlint 是专为 Playwright / coding agent 设计的运行时布局 linter：
 * 纯 DOM 几何 + 命中测试，检测 truncated text / covered controls / sibling overlap /
 * document overflow 等；自带误报抑制（嵌套不算重叠、亚像素噪声、overflow 容器跳过、
 * 等字体与动画稳定后再扫）。完全不识图、不截图。
 *
 * 用法：
 *   const report = await check_page(page, { failure_policy: {...} })
 *   expect(report.finding_failures, JSON.stringify(report)).toEqual([])
 *
 * 只把 error + high-confidence 的问题当失败，避免实验性规则的低置信噪声干扰。
 */

// 只把「确定是 bug」的当失败：error 级别 + 高置信度
const STRICT = {
  failure_policy: {
    severities: ['error'] as const,
    minimum_confidence: 'high' as const,
  },
  scroll_to_top: true,
}

/** 扫描当前页面，返回可读的失败报告 */
async function lint(page: Page) {
  const report = await check_page(page, STRICT)
  return { report, msg: JSON.stringify({
    failures: report.finding_failures,
    suppression: report.suppression_failures,
  }, null, 2) }
}

/**
 * 补 overflowlint 的盲区：native <select> 选中项文字是浏览器内部渲染，不在 DOM 文本节点，
 * overflowlint 的 DOM 几何/命中测试测不到。这里用 canvas.measureText 量 option 文字宽 vs 控件可用宽。
 * 这是通用工具覆盖不到的唯一场景，不是重复造轮子（约 20 行）。
 */
async function findClippedSelects(page: Page) {
  return await page.evaluate(() => {
    const bad: Array<{ text: string; textW: number; availW: number }> = []
    document.querySelectorAll('select').forEach(el => {
      const s = el as HTMLSelectElement
      const r = s.getBoundingClientRect()
      if (r.width === 0 || r.height === 0) return
      const cs = getComputedStyle(s)
      if (cs.display === 'none' || cs.visibility === 'hidden') return
      const text = s.options[s.selectedIndex]?.text ?? ''
      if (!text) return
      const cv = document.createElement('canvas')
      const ctx = cv.getContext('2d')!
      ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`
      const textW = ctx.measureText(text).width
      // 原生 select 下拉箭头预留 ~20px
      const availW = r.width - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0) - 20
      if (textW > availW + 2) bad.push({ text, textW: Math.round(textW), availW: Math.round(availW) })
    })
    return bad
  })
}

const PAGES = [
  'dashboard', 'status', 'tokens', 'models', 'providers', 'proxypools',
  'mcp', 'routing', 'logs', 'chat', 'sync', 'deploy', 'config',
]

for (const route of PAGES) {
  test(`文字/元素无重叠：${route}`, async ({ page }) => {
    await mockApis(page)
    await page.goto(`http://127.0.0.1:5173/#/${route}`)
    const { report, msg } = await lint(page)
    expect(report.finding_failures, `页面 ${route} 布局问题：\n${msg}`).toEqual([])
    expect(report.suppression_failures, `页面 ${route} 抑制策略问题：\n${msg}`).toEqual([])
  })
}

/**
 * 针对用户报告的场景：Providers 通道模型表里「auto（默认）」档位 select 文字被挤压重叠。
 * 展开供应商后扫描整页。
 */
test('Providers 展开后档位/协议 select 文字不被挤压重叠', async ({ page }) => {
  const provider = {
    name: 'p1', base_url: 'http://127.0.0.1:9999/v1', disabled: false,
    headers: {}, keys: [{ name: '主', 'api-key': 'sk-test' }], proxy: '',
    proxy_pool_id: '', proxy_strategy: 'none',
    channels: [{
      id: 'c1', name: 'ipv4', path: '', key_name: '主', weight: 1,
      rpm: null, max_input_tokens: null, retry: null,
      models: [
        { name: 'real-model', alias: 'alias', protocol: 'openai_chat', kind: 'chat',
          capabilities: ['vision'], context_window: null, class: '' },
      ],
    }],
  }
  await page.route('**/api/providers', r => r.fulfill({ json: { ok: true, providers: [provider] } }))
  await page.route('**/api/proxypools', r => r.fulfill({ json: { ok: true, proxy_pools: [] } }))
  await page.goto('http://127.0.0.1:5173/#/providers')
  const nameInput = page.locator('input[placeholder="provider-name"]').first()
  await expect(nameInput).toBeVisible()
  // 展开供应商卡片（第一行第一个 button = 折叠箭头）
  const card = page.locator('div').filter({ has: nameInput }).last()
  await card.locator('button').first().click()
  await expect(page.locator('select[title*="档位"]').first()).toBeVisible()

  const { report, msg } = await lint(page)
  expect(report.finding_failures, `Providers 展开后布局问题：\n${msg}`).toEqual([])
  // 补 overflowlint 盲区：native select 选项文字挤压（用户报告的「auto（默认）」重叠）
  const clipped = await findClippedSelects(page)
  expect(clipped, `Providers select 文字被挤压：\n${JSON.stringify(clipped, null, 2)}`).toEqual([])
})

async function mockApis(page: Page) {
  await page.route('**/api/**', r => r.fulfill({ json: {
    ok: true, providers: [], proxy_pools: [], pools: [], tokens: [], routing: {},
    logs: [], hosts: [], instances: [], entry: {}, sync: {},
    mcp: { tools: [], servers: [] },
  } }))
  await page.route('**/stats/**', r => r.fulfill({ json: {
    ok: true, data: [], summary: {}, providers: [], daily: [], trend: [],
  } }))
  await page.route('**/v1/models', r => r.fulfill({ json: { object: 'list', data: [] } }))
}
