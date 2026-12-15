import { useEffect, useState } from 'react'

/**
 * 延迟开关：active 持续超过 ms 才返回 true。
 * 骨架屏用它：请求在阈值内回来就不闪骨架，慢了才淡入（避免「闪一下骨架再闪一下内容」）。
 */
export function useDelayed(active: boolean, ms = 150): boolean {
  const [shown, setShown] = useState(false)
  useEffect(() => {
    if (!active) return
    const timer = setTimeout(() => setShown(true), ms)
    return () => {
      clearTimeout(timer)
      setShown(false)
    }
  }, [active, ms])
  return active && shown
}
