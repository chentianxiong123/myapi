import { useEffect, useState } from 'react'
import { Plus, Key, Copy, Trash2, Pencil, User, Check } from 'lucide-react'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'

// 后端 /api/tokens 只有 name/key 两个真实字段；不造假状态/配额/用量
interface DeviceToken { name: string; key: string }
interface EditState { name: string; key: string; isNew: boolean }

export default function Tokens() {
  const [friends, setFriends] = useState<DeviceToken[]>([])
  const [busy, setBusy] = useState(false)
  const [editing, setEditing] = useState<EditState | null>(null)
  const [showFriendKeys, setShowFriendKeys] = useState<Set<string>>(new Set())

  // 后端只返回 [{name,key}]，原样展示，不注入任何假业务字段
  async function loadTokens() {
    try {
      const r = await fetch('/api/tokens')
      const d = await r.json()
      if (d.ok && Array.isArray(d.tokens)) {
        setFriends(d.tokens.map((t: any) => ({
          name: t.name || '', key: t.key || '',
        })))
      }
    } catch { /* 后端未起/网络错，保持空列表 */ }
  }
  useEffect(() => { loadTokens() }, [])

  async function copyKey(key: string) {
    try { await navigator.clipboard.writeText(key); toast('密钥已复制') }
    catch { toast('复制失败') }
  }

  function newFriend() {
    // 新建时 key 留空——由后端 POST /api/tokens 用 CSPRNG 安全生成
    setEditing({ name: '', key: '', isNew: true })
  }

  async function saveFriend() {
    const edit = editing!
    if (!edit.name.trim()) { toast('请填设备名'); return }
    if (!edit.isNew && !edit.key) { toast('密钥缺失，请删除后重建'); return }
    try {
      const r = await fetch('/api/tokens', {
        method: edit.isNew ? 'POST' : 'PUT',
        headers: { 'Content-Type': 'application/json' },
        // 新建只传 name，key 交给后端生成；编辑传 name+key
        body: JSON.stringify(edit.isNew ? { name: edit.name } : { name: edit.name, key: edit.key }),
      })
      const d = await r.json()
      if (!d.ok) { toast(d.error || '保存失败'); return }
      setEditing(null)
      await loadTokens()
      toast(edit.isNew ? `设备密钥已创建${d.key ? `：${d.key}` : ''}` : '设备密钥已更新')
    } catch { toast('网络错误') }
  }

  async function removeFriend(t: DeviceToken) {
    if (!confirm(`删除设备「${t.name}」的密钥？`)) return
    try {
      await fetch('/api/tokens', {
        method: 'DELETE', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: t.name }),
      })
      await loadTokens()
      toast('已删除')
    } catch { toast('网络错误') }
  }

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      {/* 头部 */}
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">密钥管理</h2>
          <p className="text-sm text-gray-500">主密钥由 gateway.yaml 配置；这里管理分配给好友/设备的独立密钥</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <button onClick={newFriend} className="flex items-center gap-1.5 rounded-lg bg-gray-900 px-3 py-1.5 text-sm text-white bg-gray-900">
            <Plus className="h-4 w-4" />分享给好友
          </button>
        </div>
      </div>

      {/* 主密钥说明：后端不返回 master，也不返回用量统计，前端不展示假密钥/假统计 */}
      <div className="rounded-xl border border-gray-200 bg-white p-5 dark:border-gray-700 dark:bg-gray-800">
        <h3 className="mb-2 flex items-center gap-2 text-sm font-semibold"><Key className="h-4 w-4 text-gray-900 dark:text-white" />主密钥</h3>
        <p className="text-sm text-gray-500">主密钥由 gateway.yaml 的 auth.api_keys 配置，前端不展示明文，也不统计用量。</p>
        <p className="mt-2 text-xs text-gray-400">查看使用该密钥的请求请到「通用日志」页；工具区分靠 User-Agent。</p>
      </div>

      {/* 好友密钥（表格） */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <div className="flex items-center justify-between border-b border-gray-200 px-4 py-3 dark:border-gray-700">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><User className="h-4 w-4 text-gray-900 dark:text-white" />好友密钥</h3>
          <span className="text-xs text-gray-400">{friends.length} 个设备</span>
        </div>
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm">
            <thead><tr className="border-b border-gray-200 dark:border-gray-700">
              <th className="px-3 py-2 font-medium text-gray-500">设备名</th>
              <th className="px-3 py-2 font-medium text-gray-500">密钥</th>
              <th className="px-3 py-2 w-24"></th>
            </tr></thead>
            <tbody>
              {friends.map(f => (
                <tr key={f.name} className="border-b border-gray-100 hover:bg-gray-50 dark:border-gray-800 dark:hover:bg-gray-700/50">
                  <td className="px-3 py-2 font-medium">{f.name}</td>
                  <td className="px-3 py-2">
                    <div className="flex items-center gap-1 font-mono text-xs">
                      <span>{showFriendKeys.has(f.name) ? f.key : f.key.slice(0, 14) + '••••••'}</span>
                      <button onClick={() => { const s = new Set(showFriendKeys); s.has(f.name) ? s.delete(f.name) : s.add(f.name); setShowFriendKeys(s) }} className="text-gray-400 hover:text-gray-800 dark:text-gray-100"><Check className="h-3 w-3" /></button>
                      <button onClick={() => copyKey(f.key)} className="text-gray-400 text-gray-900 dark:text-white"><Copy className="h-3 w-3" /></button>
                    </div>
                  </td>
                  <td className="px-3 py-2">
                    <div className="flex gap-1">
                      <button onClick={() => setEditing({ name: f.name, key: f.key, isNew: false })} title="编辑" className="text-gray-400 text-gray-900 dark:text-white"><Pencil className="h-3.5 w-3.5" /></button>
                      <button onClick={() => removeFriend(f)} title="删除" className="text-gray-400 hover:text-red-600"><Trash2 className="h-3.5 w-3.5" /></button>
                    </div>
                  </td>
                </tr>
              ))}
              {friends.length === 0 && (
                <tr><td colSpan={3} className="px-4 py-8 text-center text-gray-400">还没有设备密钥——点右上「分享给好友」创建</td></tr>
              )}
            </tbody>
          </table>
        </div>
      </div>

      {/* 编辑好友密钥弹窗 */}
      {editing && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4" onClick={() => setEditing(null)}>
          <div className="w-full max-w-lg rounded-xl bg-white p-6 shadow-xl dark:bg-gray-800" onClick={e => e.stopPropagation()}>
            <div className="mb-4 flex items-center justify-between">
              <h3 className="flex items-center gap-2 text-sm font-semibold"><User className="h-4 w-4" />{editing.isNew ? '分享给好友' : '编辑设备名'}</h3>
              <button onClick={() => setEditing(null)} className="text-gray-400 hover:text-gray-800 dark:text-gray-100">✕</button>
            </div>
            <div className="space-y-3">
              <div><label className="mb-1 block text-xs text-gray-500">设备名</label>
                <input value={editing.name} onChange={e => setEditing({ ...editing, name: e.target.value })} placeholder="如 老张"
                  className="w-full rounded border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
              {!editing.isNew && (
                <div><label className="mb-1 block text-xs text-gray-500">密钥（后端生成，不可改）</label>
                  <input value={editing.key} readOnly
                    className="w-full rounded border border-gray-300 px-2 py-1.5 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
              )}
              {editing.isNew && (
                <p className="text-xs text-gray-400">密钥由后端安全生成，创建后显示在列表中。后端只存设备名与密钥，不提供额度/过期/用量等字段。</p>
              )}
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button onClick={() => setEditing(null)} className="rounded-lg border border-gray-300 px-4 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700">取消</button>
              <button onClick={saveFriend} className="rounded-lg bg-gray-900 px-4 py-1.5 text-sm text-white bg-gray-900">保存</button>
            </div>
          </div>
        </div>
      )}

      <StatusBar busy={busy} onClear={() => {}} />
    </div>
  )
}
