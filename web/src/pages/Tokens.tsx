import { useEffect, useState } from 'react'
import { Plus, Key, Copy, Trash2, Pencil, Eye, EyeOff, Crown } from 'lucide-react'
import { toast } from '@/components/Toast'
import StatusBar from '@/components/StatusBar'

// 后端 /api/tokens 返回 [{no, is_master, name, key}]：#1 = 主密钥，#2+ = 分享密钥
interface ApiToken { no: number; is_master: boolean; name: string; key: string }
interface EditState { name: string; key: string; isNew: boolean; origin?: string }

export default function Tokens() {
  const [tokens, setTokens] = useState<ApiToken[]>([])
  const [busy, setBusy] = useState(false)
  const [editing, setEditing] = useState<EditState | null>(null)
  const [showKeys, setShowKeys] = useState<Set<number>>(new Set())

  // 后端只返回真实字段（编号/主密钥标记/名称/密钥值），不造假状态或配额
  async function loadTokens() {
    try {
      const r = await fetch('/api/tokens')
      const d = await r.json()
      if (d.ok && Array.isArray(d.tokens)) {
        setTokens(d.tokens.map((t: any) => ({
          no: t.no ?? 0, is_master: !!t.is_master,
          name: t.name || '', key: t.key || '',
        })))
      }
    } catch { /* 后端未起/网络错，保持空列表 */ }
  }
  useEffect(() => { loadTokens() }, [])

  const master = tokens.find(t => t.is_master)
  const shares = tokens.filter(t => !t.is_master)

  async function copyKey(key: string) {
    try { await navigator.clipboard.writeText(key); toast('密钥已复制') }
    catch { toast('复制失败') }
  }

  function toggleKey(t: ApiToken) {
    const s = new Set(showKeys)
    s.has(t.no) ? s.delete(t.no) : s.add(t.no)
    setShowKeys(s)
  }

  async function saveEdit() {
    const edit = editing!
    if (!edit.name.trim()) { toast('请填密钥名'); return }
    if (!edit.isNew && !edit.key) { toast('密钥缺失，请删除后重建'); return }
    setBusy(true)
    try {
      const r = await fetch('/api/tokens', {
        method: edit.isNew ? 'POST' : 'PUT',
        headers: { 'Content-Type': 'application/json' },
        // 新建只传 name（key 由后端 CSPRNG 生成）；改名传原 name + new_name + key
        body: JSON.stringify(edit.isNew ? { name: edit.name } : { name: edit.origin ?? edit.name, new_name: edit.name, key: edit.key }),
      })
      const d = await r.json()
      if (!d.ok) { toast(d.error || '保存失败'); return }
      setEditing(null)
      await loadTokens()
      toast(edit.isNew ? `分享密钥已创建${d.key ? `：${d.key}` : ''}` : '密钥名已更新')
    } catch { toast('网络错误') }
    finally { setBusy(false) }
  }

  async function removeToken(t: ApiToken) {
    if (t.is_master) { toast('主密钥不可删除（删除后网关鉴权会中断）'); return }
    if (!confirm(`删除「${t.name}」（#${t.no}）的密钥？`)) return
    try {
      const r = await fetch('/api/tokens', {
        method: 'DELETE', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ name: t.name }),
      })
      const d = await r.json()
      if (!d.ok) { toast(d.error || '删除失败'); return }
      await loadTokens()
      toast('已删除')
    } catch { toast('网络错误') }
  }

  const masked = (key: string) => (key.length > 14 ? key.slice(0, 14) + '••••••' : key)

  return (
    <div className="h-full space-y-4 overflow-y-auto overscroll-contain px-4 pb-4 md:px-6 md:pb-6">
      {/* 头部 */}
      <div className="sticky top-0 z-20 flex flex-col gap-3 border-b border-gray-200/60 bg-gray-50 py-3 md:flex-row md:items-center md:justify-between dark:border-gray-700/60 dark:bg-gray-900">
        <div>
          <h2 className="text-lg font-semibold">密钥管理</h2>
          <p className="text-sm text-gray-500">主密钥（#1）用于你自己；分享密钥（#2+）分给好友/设备</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <button onClick={() => setEditing({ name: '', key: '', isNew: true })} disabled={!master} className="flex items-center gap-1.5 rounded-lg bg-gray-900 px-3 py-1.5 text-sm text-white disabled:opacity-40">
            <Plus className="h-4 w-4" />新增分享密钥
          </button>
        </div>
      </div>

      {/* 主密钥（一定有，不可删） */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <div className="flex items-center justify-between border-b border-gray-200 px-4 py-3 dark:border-gray-700">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Crown className="h-4 w-4 text-gray-900 dark:text-white" />主密钥</h3>
          <span className="text-xs text-gray-400">用于你自己（网关鉴权）</span>
        </div>
        {master ? (
          <div className="flex flex-wrap items-center gap-3 px-4 py-3">
            <span className="inline-flex items-center gap-1 rounded bg-gray-900 px-1.5 py-0.5 font-mono text-xs text-white"><Crown className="h-3 w-3" />#{master.no}</span>
            <span className="font-medium">{master.name}</span>
            <span className="flex items-center gap-1 font-mono text-xs">
              <span>{showKeys.has(master.no) ? master.key : masked(master.key)}</span>
              <button onClick={() => toggleKey(master)} title="显示/隐藏" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100">{showKeys.has(master.no) ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}</button>
              <button onClick={() => copyKey(master.key)} title="复制" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100"><Copy className="h-3.5 w-3.5" /></button>
            </span>
            <button onClick={() => setEditing({ name: master.name, key: master.key, isNew: false, origin: master.name })} title="改名" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100"><Pencil className="h-3.5 w-3.5" /></button>
          </div>
        ) : (
          <div className="px-4 py-6 text-center text-xs text-gray-400">主密钥缺失（网关鉴权可能中断，请检查配置）</div>
        )}
      </div>

      {/* 分享密钥（#2+，分给好友/设备） */}
      <div className="rounded-xl border border-gray-200 bg-white dark:border-gray-700 dark:bg-gray-800">
        <div className="flex items-center justify-between border-b border-gray-200 px-4 py-3 dark:border-gray-700">
          <h3 className="flex items-center gap-2 text-sm font-semibold"><Key className="h-4 w-4 text-gray-900 dark:text-white" />分享密钥</h3>
          <span className="text-xs text-gray-400">分给好友/设备（#2+）· {shares.length} 个</span>
        </div>
        {shares.length ? (
          <div className="overflow-x-auto">
            <table className="w-full text-left text-sm">
              <thead><tr className="border-b border-gray-200 dark:border-gray-700">
                <th className="w-14 px-3 py-2 font-medium text-gray-500">编号</th>
                <th className="px-3 py-2 font-medium text-gray-500">密钥名</th>
                <th className="px-3 py-2 font-medium text-gray-500">密钥</th>
                <th className="w-24 px-3 py-2"></th>
              </tr></thead>
              <tbody>
                {shares.map(t => (
                  <tr key={t.no} className="border-b border-gray-100 hover:bg-gray-50 dark:border-gray-800 dark:hover:bg-gray-700/50">
                    <td className="px-3 py-2">
                      <span className="inline-flex items-center rounded bg-gray-100 px-1.5 py-0.5 font-mono text-xs text-gray-600 dark:bg-gray-700 dark:text-gray-300">#{t.no}</span>
                    </td>
                    <td className="px-3 py-2 font-medium">{t.name}</td>
                    <td className="px-3 py-2">
                      <div className="flex items-center gap-1 font-mono text-xs">
                        <span>{showKeys.has(t.no) ? t.key : masked(t.key)}</span>
                        <button onClick={() => toggleKey(t)} title="显示/隐藏" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100">{showKeys.has(t.no) ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}</button>
                        <button onClick={() => copyKey(t.key)} title="复制" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100"><Copy className="h-3.5 w-3.5" /></button>
                      </div>
                    </td>
                    <td className="px-3 py-2">
                      <div className="flex gap-1">
                        <button onClick={() => setEditing({ name: t.name, key: t.key, isNew: false, origin: t.name })} title="改名" className="text-gray-400 hover:text-gray-800 dark:hover:text-gray-100"><Pencil className="h-3.5 w-3.5" /></button>
                        <button onClick={() => removeToken(t)} title="删除" className="text-gray-400 hover:text-red-600"><Trash2 className="h-3.5 w-3.5" /></button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="px-4 py-6 text-center text-xs text-gray-400">还没有分享密钥——点右上「新增分享密钥」分给好友/设备</div>
        )}
      </div>

      {/* 编辑弹窗（新建分享密钥 / 改名） */}
      {editing && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4" onClick={() => setEditing(null)}>
          <div className="w-full max-w-lg rounded-xl bg-white p-6 shadow-xl dark:bg-gray-800" onClick={e => e.stopPropagation()}>
            <div className="mb-4 flex items-center justify-between">
              <h3 className="flex items-center gap-2 text-sm font-semibold"><Key className="h-4 w-4" />{editing.isNew ? '新增分享密钥' : '改名'}</h3>
              <button onClick={() => setEditing(null)} className="text-gray-400 hover:text-gray-800 dark:text-gray-100">✕</button>
            </div>
            <div className="space-y-3">
              <div><label className="mb-1 block text-xs text-gray-500">密钥名</label>
                <input value={editing.name} onChange={e => setEditing({ ...editing, name: e.target.value })} placeholder="如 老张"
                  className="w-full rounded border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-600 dark:bg-gray-700" /></div>
              {!editing.isNew && (
                <div><label className="mb-1 block text-xs text-gray-500">密钥（后端生成，不可改）</label>
                  <input value={editing.key} readOnly
                    className="w-full rounded border border-gray-300 px-2 py-1.5 font-mono text-xs dark:border-gray-600 dark:bg-gray-700" /></div>
              )}
              {editing.isNew && (
                <p className="text-xs text-gray-400">密钥由后端安全生成，创建后显示在列表中。后端只存密钥名与密钥值，不提供额度/过期/用量等字段。</p>
              )}
            </div>
            <div className="mt-5 flex justify-end gap-2">
              <button onClick={() => setEditing(null)} className="rounded-lg border border-gray-300 px-4 py-1.5 text-sm hover:bg-gray-50 dark:border-gray-600 dark:hover:bg-gray-700">取消</button>
              <button onClick={saveEdit} className="rounded-lg bg-gray-900 px-4 py-1.5 text-sm text-white">保存</button>
            </div>
          </div>
        </div>
      )}

      <StatusBar busy={busy} onClear={() => {}} />
    </div>
  )
}
