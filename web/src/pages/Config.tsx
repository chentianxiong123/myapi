import { useEffect, useState } from 'react'
import { RotateCcw, Save } from 'lucide-react'
import { api } from '@/lib/api'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'
import type { RuntimeSetting } from '@/lib/types'

export default function Config() {
  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      <div className="sticky top-0 z-20 border-b border-gray-200/60 bg-gray-50 py-3 dark:border-gray-700/60 dark:bg-gray-900">
        <h2 className="text-lg font-semibold">运行时配置</h2>
        <p className="text-sm text-gray-500">
          runtime.db 的旋钮：与 gateway.yaml 分离，改完重启网关生效（Provider/路由/密钥都在各自页面）
        </p>
      </div>
      <RuntimeSettings />
      <StatusBar busy={false} />
    </div>
  )
}

/** 运行时配置分区（DB settings，改完重启网关生效）。 */
function RuntimeSettings() {
  const [items, setItems] = useState<RuntimeSetting[]>([])
  const [edits, setEdits] = useState<Record<string, string>>({})
  const [saving, setSaving] = useState(false)
  const [resetting, setResetting] = useState(false)

  useEffect(() => {
    load()
  }, [])

  async function resetAll() {
    // 恢复默认 = 清空所有运行时配置（含登录密码/透传规则）
    if (!window.confirm('确定恢复默认设置？将清空所有运行时配置（含登录密码、透传规则），并回落到默认值。')) return
    setResetting(true)
    try {
      const res = await api.resetSettings()
      if (!res.ok) throw new Error(res.error || '恢复失败')
      toast('已恢复默认设置')
      await load()
    } catch (e) {
      toast('恢复失败：' + (e instanceof Error ? e.message : String(e)))
    } finally {
      setResetting(false)
    }
  }

  async function load() {
    try {
      const data = await api.getSettings()
      setItems(data.items || [])
      setEdits({})
    } catch {
      setItems([])
    }
  }

  async function saveOne(key: string) {
    const value = edits[key]!
    setSaving(true)
    try {
      const res = await api.setSetting(key, value)
      if (!res.ok) throw new Error(res.error || '保存失败')
      toast('已保存，重启网关后生效')
      await load()
    } catch (e) {
      toast('保存失败：' + (e instanceof Error ? e.message : String(e)))
    } finally {
      setSaving(false)
    }
  }

  const on = (v: string) => v === 'true' || v === 'on' || v === '1'

  return (
    <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
      <div className="mb-1 flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h3 className="text-sm font-semibold">运行时参数</h3>
          <span className="rounded bg-gray-100 px-1.5 py-0.5 text-[10px] text-gray-700 dark:bg-gray-800/30 dark:text-gray-400">
            DB
          </span>
        </div>
        <button
          onClick={resetAll}
          disabled={resetting}
          className="flex items-center gap-1.5 rounded-lg border border-gray-300 px-3 py-1 text-xs hover:bg-gray-50 disabled:opacity-40 dark:border-gray-600 dark:hover:bg-gray-700"
        >
          <RotateCcw className="h-3 w-3" />
          {resetting ? '恢复中…' : '恢复默认设置'}
        </button>
      </div>
      <p className="mb-4 text-xs text-gray-400">
        存于 runtime.db，与 gateway.yaml 分离；改完重启网关生效。留空=用默认值。
      </p>
      <div className="space-y-3">
        {items.map(it => {
          const cur = edits[it.key] ?? it.value
          const isBool = it.type === 'bool'
          const isOn = on(cur)
          return (
            <div key={it.key} className="flex flex-wrap items-start gap-x-3 gap-y-2">
              <div className="w-40 shrink-0 pt-0.5">
                <label className="mb-1 block text-xs text-gray-500">{it.label}</label>
                <div className="font-mono text-[10px] text-gray-400">{it.key}</div>
              </div>
              <div className="flex items-center gap-2">
                {isBool ? (
                  <button
                    onClick={() =>
                      setEdits(prev => ({ ...prev, [it.key]: isOn ? 'false' : 'true' }))
                    }
                    className={`relative h-5 w-9 shrink-0 rounded-full transition-colors ${
                      isOn ? 'bg-teal-500' : 'bg-gray-300 dark:bg-gray-600'
                    }`}
                    aria-label={it.label}
                  >
                    <span
                      className={`absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform ${
                        isOn ? 'translate-x-4' : 'translate-x-0.5'
                      }`}
                    />
                  </button>
                ) : (
                  <input
                    value={cur}
                    onChange={e => setEdits(prev => ({ ...prev, [it.key]: e.target.value }))}
                    type={it.type === 'password' ? 'password' : 'text'}
                    className="w-32 rounded border border-gray-300 px-2 py-1 text-sm dark:border-gray-600 dark:bg-gray-700"
                  />
                )}
                <button
                  onClick={() => saveOne(it.key)}
                  disabled={saving || cur === it.value}
                  className="flex shrink-0 items-center gap-1 rounded-lg border border-gray-300 px-3 py-1 text-xs hover:bg-gray-50 disabled:opacity-40 dark:border-gray-600 dark:hover:bg-gray-700"
                >
                  <Save className="h-3 w-3" />
                  保存
                </button>
              </div>
              <span className="pt-1.5 text-xs text-gray-400">{it.desc}</span>
            </div>
          )
        })}
        {items.length === 0 && (
          <div className="text-xs text-gray-400">未加载到运行时参数（网关可能未启动）</div>
        )}
      </div>
    </div>
  )
}
