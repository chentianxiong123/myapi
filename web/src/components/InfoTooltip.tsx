import { useState } from 'react'
import { Info } from 'lucide-react'

/** 悬浮提示：说明性文字收进 hover tooltip，不占版面（统一用这个加说明，不再写长段灰色文字） */
export default function InfoTooltip({ text, className }: { text: string; className?: string }) {
  const [show, setShow] = useState(false)
  return (
    <span
      className={`relative inline-flex ${className ?? ''}`}
      onMouseEnter={() => setShow(true)}
      onMouseLeave={() => setShow(false)}
      onFocus={() => setShow(true)}
      onBlur={() => setShow(false)}
    >
      <Info className="h-3.5 w-3.5 cursor-help text-gray-400 hover:text-gray-600 dark:hover:text-gray-300" />
      {show && (
        <span className="absolute bottom-full left-1/2 z-50 mb-1.5 w-64 -translate-x-1/2 rounded-lg border border-gray-200 bg-white px-3 py-2 text-xs leading-relaxed text-gray-600 shadow-lg dark:border-gray-600 dark:bg-gray-800 dark:text-gray-300">
          {text}
        </span>
      )}
    </span>
  )
}
