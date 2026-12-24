/**
 * ImageViewer — 图片标签的内容：一个 <img>，字节从 daemon 的 GET /file?path= 取。
 *
 * 工具条：适应窗口 / 原始大小 / 缩小 / 放大 / 旋转 90°；Ctrl（macOS 上 Cmd）+ 滚轮连续缩放。
 * 放大到超出画面后拖拽平移；透明像素底下垫极淡棋盘格（--muted），不写死灰。
 * 尺寸取 naturalWidth × naturalHeight（<img> 解码后的真值）；文件大小从 fs.list 那一条的
 * size_bytes 取——字节通道只有正文，没有读得到的长度头。解码不了（扩展名认得但内容坏了、
 * 或端点拒绝）只说一句「浏览器不支持此格式，用系统程序打开」：preload 桥里没有打开系统
 * 程序的通道，不画假按钮。
 */
import { useEffect, useRef, useState } from 'react'
import { Maximize, RotateCw, Square, ZoomIn, ZoomOut } from 'lucide-react'
import { fileUrl } from '@/api/fileUrl'
import { listDir } from '@/api/fs'
import { fileBaseName, parentDir, sameFolder } from '@/lib/paths'
import { IconButton } from '@/components/ui/icon-button'
import { formatBytes } from './fileSize'

/** 缩放下限：再小整张图只剩几个像素，看不出是什么 */
const MIN_SCALE = 0.1
/** 缩放上限：一个图像素铺成 16×16 的方块，再多也没有细节可看 */
const MAX_SCALE = 16
/** 工具条一格与 Ctrl+滚轮一格的倍率 */
const ZOOM_STEP = 1.25
/** 棋盘格一格的边长（CSS 像素）：看得清又不成块的一档 */
const CHECKER_TILE_PX = 16

function clampScale(scale: number): number {
  return Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale))
}

export function ImageViewer({ filePath }: { filePath: string }) {
  const [natural, setNatural] = useState<{ width: number; height: number } | null>(null)
  const [failed, setFailed] = useState(false)
  const [sizeBytes, setSizeBytes] = useState<number | null>(null)
  const [stage, setStage] = useState({ width: 0, height: 0 })
  const [zoom, setZoom] = useState<number | 'fit'>('fit')
  const [rotation, setRotation] = useState(0)
  const [pan, setPan] = useState({ x: 0, y: 0 })
  const [dragging, setDragging] = useState(false)
  const stageRef = useRef<HTMLDivElement>(null)
  const dragRef = useRef<{
    pointerId: number
    startX: number
    startY: number
    fromX: number
    fromY: number
  } | null>(null)

  // 舞台尺寸：适应窗口要用当下能占的宽高；ResizeObserver 一挂上就先送一次当前尺寸
  useEffect(() => {
    const element = stageRef.current
    if (element === null) return
    const observer = new ResizeObserver(() => {
      setStage({ width: element.clientWidth, height: element.clientHeight })
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  // 文件大小：字节通道没有长度头，从 fs.list 这一层的条目上取（和文件树同一个数）
  useEffect(() => {
    let cancelled = false
    listDir(parentDir(filePath), '')
      .then((listing) => {
        if (cancelled) return
        const entry = listing.entries.find((item) => sameFolder(item.path, filePath))
        if (entry?.size_bytes !== null && entry?.size_bytes !== undefined) setSizeBytes(Number(entry.size_bytes))
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [filePath])

  const rotated = rotation % 180 !== 0
  const boxWidth = natural === null ? 0 : rotated ? natural.height : natural.width
  const boxHeight = natural === null ? 0 : rotated ? natural.width : natural.height
  const fitScale =
    boxWidth > 0 && boxHeight > 0 && stage.width > 0 && stage.height > 0
      ? Math.min(stage.width / boxWidth, stage.height / boxHeight, 1)
      : 1
  const scale = zoom === 'fit' ? fitScale : zoom
  const pannable = natural !== null && (boxWidth * scale > stage.width || boxHeight * scale > stage.height)

  const applyZoom = (next: (current: number) => number): void => {
    setZoom((previous) => clampScale(next(previous === 'fit' ? fitScale : previous)))
    setPan({ x: 0, y: 0 })
  }
  const zoomIn = (): void => applyZoom((current) => current * ZOOM_STEP)
  const zoomOut = (): void => applyZoom((current) => current / ZOOM_STEP)

  // Ctrl/Cmd + 滚轮缩放：React 的 onWheel 是 passive，preventDefault 不生效，挂原生非 passive 监听
  useEffect(() => {
    const element = stageRef.current
    if (element === null) return
    const onWheel = (event: WheelEvent): void => {
      if (!event.ctrlKey && !event.metaKey) return
      event.preventDefault()
      setZoom((previous) => {
        const current = previous === 'fit' ? fitScale : previous
        return clampScale(event.deltaY < 0 ? current * ZOOM_STEP : current / ZOOM_STEP)
      })
      setPan({ x: 0, y: 0 })
    }
    element.addEventListener('wheel', onWheel, { passive: false })
    return () => element.removeEventListener('wheel', onWheel)
  }, [fitScale])

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>): void => {
    if (!pannable) return
    event.currentTarget.setPointerCapture(event.pointerId)
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      fromX: pan.x,
      fromY: pan.y,
    }
    setDragging(true)
  }
  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>): void => {
    const drag = dragRef.current
    if (drag === null || drag.pointerId !== event.pointerId) return
    setPan({ x: drag.fromX + event.clientX - drag.startX, y: drag.fromY + event.clientY - drag.startY })
  }
  const endDrag = (event: React.PointerEvent<HTMLDivElement>): void => {
    if (dragRef.current === null || dragRef.current.pointerId !== event.pointerId) return
    dragRef.current = null
    setDragging(false)
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-7 shrink-0 items-center gap-2 bg-muted/30 px-3 text-xs text-muted-foreground">
        <span className="min-w-0 flex-1 truncate">
          {natural === null ? '…' : `${natural.width} × ${natural.height}`}
          {sizeBytes !== null && ` · ${formatBytes(sizeBytes)}`}
          {` · ${Math.round(scale * 100)}%`}
        </span>
        <IconButton
          aria-label="适应窗口"
          title="适应窗口"
          onClick={() => {
            setZoom('fit')
            setPan({ x: 0, y: 0 })
          }}
        >
          <Maximize aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="原始大小"
          title="原始大小（100%）"
          onClick={() => {
            setZoom(1)
            setPan({ x: 0, y: 0 })
          }}
        >
          <Square aria-hidden="true" />
        </IconButton>
        <IconButton aria-label="缩小" title="缩小（Ctrl+滚轮）" onClick={zoomOut}>
          <ZoomOut aria-hidden="true" />
        </IconButton>
        <IconButton aria-label="放大" title="放大（Ctrl+滚轮）" onClick={zoomIn}>
          <ZoomIn aria-hidden="true" />
        </IconButton>
        <IconButton
          aria-label="旋转 90°"
          title="旋转 90°"
          onClick={() => {
            setRotation((angle) => (angle + 90) % 360)
            setPan({ x: 0, y: 0 })
          }}
        >
          <RotateCw aria-hidden="true" />
        </IconButton>
      </div>
      {failed ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
          <p className="text-sm break-all text-foreground">打不开「{fileBaseName(filePath)}」</p>
          <p className="text-xs text-muted-foreground">浏览器不支持此格式，用系统程序打开。</p>
        </div>
      ) : (
        <div
          ref={stageRef}
          className="relative flex min-h-0 flex-1 touch-none items-center justify-center overflow-hidden select-none"
          style={{ cursor: pannable ? (dragging ? 'grabbing' : 'grab') : 'default' }}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          <img
            src={fileUrl(filePath)}
            alt={fileBaseName(filePath)}
            decoding="async"
            draggable={false}
            onLoad={(event) => {
              const image = event.currentTarget
              setNatural({ width: image.naturalWidth, height: image.naturalHeight })
            }}
            onError={() => setFailed(true)}
            className="max-w-none"
            style={{
              visibility: natural === null ? 'hidden' : 'visible',
              transform: `translate(${pan.x}px, ${pan.y}px) rotate(${rotation}deg) scale(${scale})`,
              transformOrigin: 'center',
              // 透明像素底下露的是这层棋盘格：用 --muted（随主题走），不写死灰
              backgroundImage: 'repeating-conic-gradient(var(--muted) 0% 25%, transparent 0% 50%)',
              backgroundSize: `${CHECKER_TILE_PX}px ${CHECKER_TILE_PX}px`,
            }}
          />
        </div>
      )}
    </div>
  )
}
