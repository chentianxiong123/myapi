import { defineConfig, devices } from '@playwright/test'
import { existsSync } from 'node:fs'

/**
 * 优先复用系统已装浏览器，绝不触发 npx playwright install 下载。
 * 顺序：显式覆盖 > 系统 Chrome > 本机已有 Chromium > Playwright 默认（本机已装时才可用）
 */
function findBrowser(): string | undefined {
  const home = process.env.LOCALAPPDATA ?? process.env.HOME ?? ''
  const candidates = [
    process.env.PW_CHROMIUM_EXECUTABLE,
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
    'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
    '/usr/bin/google-chrome', '/usr/bin/chromium', '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    `${home}\\ms-playwright\\chromium-1248\\chrome-win64\\chrome.exe`,
    `${home}/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome`,
  ]
  return candidates.find(p => p && existsSync(p))
}
const executablePath = findBrowser()
const launchOptions = executablePath ? { executablePath } : {}

export default defineConfig({
  // E2E 测试目录（与单元测试 src/**/*.test.tsx 分开，Vitest 不收集）
  testDir: './e2e',
  // 超时
  timeout: 30_000,
  expect: { timeout: 5_000 },
  // 失败重跑
  retries: process.env.CI ? 1 : 0,
  // 并行（CI 单进程，本地并行）
  workers: process.env.CI ? 1 : undefined,
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: {
    // 可选本机 Chromium 覆盖（不影响默认安装）
    launchOptions,
    // baseURL 与 Vite dev server 一致
    baseURL: 'http://localhost:5173',
    // 失败留痕
    trace: 'on-first-retry',
    screenshot: 'only-on-failure',
    video: 'off',
  },
  projects: [
    { name: 'chromium-desktop', use: { ...devices['Desktop Chrome'] } },
    // 移动端：chromium 内核 + iPhone 14 视口（不装 webkit，只需 chromium）
    {
      name: 'mobile',
      use: {
        ...devices['iPhone 14'],
        // 覆盖为 chromium（iPhone 14 默认 webkit 需额外下载）
        browserName: 'chromium',
      },
    },
  ],
  // 自动启动 dev server（复用已有 5173 则不重复启动）
  webServer: {
    command: 'npm run dev -- --host 0.0.0.0',
    url: 'http://localhost:5173',
    reuseExistingServer: !process.env.CI,
    stdout: 'ignore',
    stderr: 'ignore',
    timeout: 60_000,
  },
})
