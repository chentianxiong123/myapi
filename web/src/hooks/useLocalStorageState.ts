import { useEffect, useState } from 'react'

/**
 * 前端配置持久化到 localStorage（列勾选、条数、每页条数等）。
 * 刷新/重开页面后保留；首次没有存储时返回 initial。
 * 读不到（隐私模式/JSON 损坏）时回退 initial，不抛错。
 */
export function useLocalStorageState<T>(key: string, initial: T): [T, (v: T) => void] {
  const [value, setValue] = useState<T>(() => {
    try {
      const raw = localStorage.getItem(key)
      return raw === null ? initial : (JSON.parse(raw) as T)
    } catch {
      return initial
    }
  })

  useEffect(() => {
    try {
      localStorage.setItem(key, JSON.stringify(value))
    } catch {
      /* 隐私模式或配额满：仅本次会话生效，不报错 */
    }
  }, [key, value])

  return [value, setValue]
}
