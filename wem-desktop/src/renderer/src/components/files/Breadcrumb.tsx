/**
 * Breadcrumb — 文件标签顶部的路径面包屑：crates › wem › src › lib.rs
 *
 * 点目录 = 把工作台的文件夹换成它（在应用里看它，不交给系统）；最后一级是当前文件，只高亮、不可点。放不下时从
 * 左边把目录折成一个「…」，整条路径仍在 title 里，不撑破标签。没打开文件夹（只读查看、
 * 文件夹外）时没有路径可点，只剩文件名。换文件时调用方要换 key：折掉的数量从新文件重算。
 */

import { Fragment, useLayoutEffect, useRef, useState } from 'react'
import { fileBaseName, joinSegments, relativeSegments } from '@/lib/paths'
import { useFolderStore } from '@/stores/folderStore'
import { Button } from '@/components/ui/button'

export function Breadcrumb({ folder, filePath }: { folder: string | null; filePath: string }) {
  const segments = folder === null ? null : relativeSegments(folder, filePath)
  const directories = segments?.slice(0, -1) ?? []
  const file = segments === null ? fileBaseName(filePath) : segments[segments.length - 1]
  /** 从左边折掉的目录数：放不下就多折一级 */
  const [hiddenCount, setHiddenCount] = useState(0)
  const container = useRef<HTMLDivElement>(null)
  const lastWidth = useRef<number | null>(null)

  // 折几级靠量：容器多宽、内容多宽都是外部事实，所以 setState 只在 ResizeObserver 的回调里。
  // effect 不带依赖：每次重画后重新 observe，观察者下一帧再量一次，直到放得下或目录折完。
  // 容器宽度变了（窗口拉宽、窗格拉宽）就先全部放回来，再按需重折。
  useLayoutEffect(() => {
    const element = container.current
    if (element === null || directories.length === 0) return
    const observer = new ResizeObserver(() => {
      const width = element.clientWidth
      const resized = lastWidth.current !== width
      lastWidth.current = width
      if (resized) setHiddenCount(0)
      if (element.scrollWidth > element.clientWidth) {
        setHiddenCount((count) => (resized ? 1 : Math.min(count + 1, directories.length)))
      }
    })
    observer.observe(element)
    return () => observer.disconnect()
  })

  return (
    <div ref={container} className="flex min-w-0 flex-1 items-center overflow-hidden" title={filePath}>
      {hiddenCount > 0 && (
        <>
          <span
            className="shrink-0 px-1 text-muted-foreground"
            title={directories.slice(0, hiddenCount).join(' › ')}
          >
            …
          </span>
          <Chevron />
        </>
      )}
      {directories.slice(hiddenCount).map((directory, index) => {
        // 这一级的绝对路径：文件夹 + 到它为止的每一段（折起来的那些也算在内）
        const absolute = folder === null ? null : joinSegments(folder, directories.slice(0, hiddenCount + index + 1))
        return (
          <Fragment key={absolute ?? directory}>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              onClick={() => {
                if (absolute !== null) useFolderStore.getState().setDir(absolute)
              }}
              title={absolute === null ? undefined : `${absolute}（点一下把工作台的文件夹换成它）`}
              className="h-auto shrink-0 rounded-sm px-1 py-0 text-xs font-normal text-muted-foreground"
            >
              {directory}
            </Button>
            <Chevron />
          </Fragment>
        )
      })}
      <span className="min-w-0 truncate px-1 font-medium text-foreground">{file}</span>
    </div>
  )
}

function Chevron() {
  return <span className="shrink-0 px-1 text-muted-foreground">›</span>
}
