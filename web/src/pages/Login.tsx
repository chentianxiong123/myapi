import { useState } from 'react'
import { Lock } from 'lucide-react'

/** 面板登录页：POST /api/login（可关闭——enabled=false 时 App 守卫不渲染本页）。 */
export default function Login({ onSuccess }: { onSuccess: () => void }) {
  const [pw, setPw] = useState('')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState('')

  async function submit(e: React.FormEvent) {
    e.preventDefault()
    setBusy(true)
    setErr('')
    try {
      const res = await fetch('/api/login', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ password: pw }),
      })
      const data = await res.json()
      if (data.ok && data.authenticated) {
        onSuccess()
        return
      }
      setErr(data.error || (res.status === 401 ? '密码错误' : '登录失败'))
    } catch {
      setErr('网络错误，请重试')
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex h-svh items-center justify-center bg-gray-50 px-4 dark:bg-gray-950">
      <form
        onSubmit={submit}
        className="w-full max-w-sm rounded-2xl border border-gray-200 bg-white p-8 shadow-sm dark:border-gray-700 dark:bg-gray-900"
      >
        <div className="mb-6 flex flex-col items-center gap-2">
          <div className="flex h-11 w-11 items-center justify-center rounded-xl bg-teal-500 text-white">
            <Lock className="h-5 w-5" />
          </div>
          <h1 className="text-lg font-semibold">面板登录</h1>
          <p className="text-xs text-gray-400">输入面板登录密码（runtime.db · panel_password）</p>
        </div>
        <input
          autoFocus
          type="password"
          value={pw}
          onChange={e => setPw(e.target.value)}
          placeholder="密码"
          className="w-full rounded-lg border border-gray-300 px-3 py-2 text-sm outline-none focus:border-teal-500 dark:border-gray-600 dark:bg-gray-800"
        />
        {err && <div className="mt-2 text-xs text-red-500">{err}</div>}
        <button
          type="submit"
          disabled={busy || !pw}
          className="mt-4 w-full rounded-lg bg-teal-500 px-3 py-2 text-sm font-medium text-white hover:bg-teal-600 disabled:opacity-50"
        >
          {busy ? '登录中…' : '登录'}
        </button>
      </form>
    </div>
  )
}
