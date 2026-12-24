/**
 * PdfViewer — PDF 标签的内容：pdfjs-dist 把当前页画到 canvas，叠一层可选中复制的文本层。
 *
 * 为什么不用 Electron 自带的 PDF 阅读器（iframe 指向 /file 地址）：spike 过，Electron 42 里
 * Chromium 的 PDF 扩展页起不来（sandboxed_renderer.bundle.js 执行失败），iframe 一片空白；
 * 浏览器模式能画，但桌面端是主战场，只好用 pdfjs-dist（Mozilla，Apache-2.0）自己画。
 *
 * 字节从 daemon 的 GET /file?path= 取（fetch；Electron 与浏览器代理两条路都通）。
 * 单页渲染：工具条给页码导航、± 缩放与「更多」（适合宽度 / 适合页 / 100% / 旋转 / 缩略图侧栏）；
 * 文本层用 pdfjs 的 TextLayer。CMap、标准字体与 wasm 从随包打进产物的 pdfjs-dist 资源里
 * 按文件名取（BinaryDataFactory，useWorkerFetch: false）——CJK 的预定义 CMap 与未嵌入的
 * 标准字体才画得出来。worker 用 ?worker&inline 打成 Blob：生产页从 file:// 加载，
 * new Worker('file://…') 会被 Chromium 拒（同 monaco.ts 的写法）。
 * 加密的 PDF 只说「受密码保护，暂不支持」，不做密码框。
 */
import { useEffect, useRef, useState, type CSSProperties } from 'react'
import {
  ChevronLeft,
  ChevronRight,
  MoreHorizontal,
  MoveHorizontal,
  PanelLeft,
  RotateCw,
  Scan,
  Square,
  ZoomIn,
  ZoomOut,
} from 'lucide-react'
import * as pdfjs from 'pdfjs-dist'
import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist'
import PdfWorker from 'pdfjs-dist/build/pdf.worker.min.mjs?worker&inline'
import { fileUrl } from '@/api/fileUrl'
import { fileBaseName } from '@/lib/paths'
import { Button } from '@/components/ui/button'
import { IconButton } from '@/components/ui/icon-button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { SkeletonList } from '@/components/ui/skeleton'
import './PdfViewer.css'

/** 100% = PDF 的 72 dpi 铺到 96 CSS px/in（与浏览器打印预览同一口径） */
const CSS_UNITS = 96 / 72
/** 缩放范围：25% 以下看不清字，400% 以上一页翻十几屏 */
const MIN_ZOOM_PERCENT = 25
const MAX_ZOOM_PERCENT = 400
/** 工具条与 Ctrl+滚轮一格的倍率 */
const ZOOM_STEP = 1.25
/** 页面四周留白（CSS 像素）：16 的倍数里最小能衬出纸张阴影的一档 */
const PAGE_MARGIN_PX = 16
/** 侧栏一页缩略图的宽 */
const THUMB_WIDTH_PX = 88

let sharedWorker: Worker | null = null

/** 一只 worker 活到页面结束：文档 destroy 不终止它，换标签不用重起 worker */
function pdfWorkerPort(): Worker {
  if (sharedWorker === null) {
    sharedWorker = new PdfWorker()
    pdfjs.GlobalWorkerOptions.workerPort = sharedWorker
  }
  return sharedWorker
}

/** 路径映射成「文件名 → URL」：pdfjs 只按文件名要资源 */
function byFileName(files: Record<string, string>): Record<string, string> {
  const map: Record<string, string> = {}
  for (const [path, url] of Object.entries(files)) {
    map[path.slice(path.lastIndexOf('/') + 1)] = url
  }
  return map
}

// 随包资源由 Vite 按 ?url 发成带指纹的文件，URL 随打包器算（开发与 Electron 的 file:// 页各自正确）
const CMAP_URLS = byFileName(
  import.meta.glob('../../../../../node_modules/pdfjs-dist/cmaps/*.bcmap', {
    query: '?url',
    import: 'default',
    eager: true,
  }) as Record<string, string>,
)
const STANDARD_FONT_URLS = byFileName(
  import.meta.glob('../../../../../node_modules/pdfjs-dist/standard_fonts/*', {
    query: '?url',
    import: 'default',
    eager: true,
  }) as Record<string, string>,
)
const WASM_URLS = byFileName(
  import.meta.glob('../../../../../node_modules/pdfjs-dist/wasm/*.wasm', {
    query: '?url',
    import: 'default',
    eager: true,
  }) as Record<string, string>,
)

/**
 * pdfjs 在 worker 里要内置资源时回到主线程取（worker 里 fetch 在这些资源路径上没有共识）。
 * pdfjs 收的是构造器（它自己 new 一个，再调 fetch），不能交一个现成的对象。
 */
class BundledBinaryDataFactory {
  async fetch({ kind, filename }: { kind: string; filename: string }): Promise<Uint8Array> {
    const table =
      kind === 'cMapUrl'
        ? CMAP_URLS
        : kind === 'standardFontDataUrl'
          ? STANDARD_FONT_URLS
          : kind === 'wasmUrl'
            ? WASM_URLS
            : null
    if (table === null) throw new Error(`没有这种随包资源：${kind}`)
    const url = table[filename]
    if (url === undefined) throw new Error(`没有随包资源：${kind} ${filename}`)
    const response = await fetch(url)
    if (!response.ok) throw new Error(`取随包资源失败：${filename}`)
    return new Uint8Array(await response.arrayBuffer())
  }
}

function clampZoomPercent(percent: number): number {
  return Math.min(MAX_ZOOM_PERCENT, Math.max(MIN_ZOOM_PERCENT, Math.round(percent)))
}

/** 侧栏一页缩略图：滚进视野才画，翻页或关侧栏就取消 */
function PdfThumb({
  doc,
  pageNumber,
  current,
  onSelect,
}: {
  doc: PDFDocumentProxy
  pageNumber: number
  current: boolean
  onSelect: (page: number) => void
}) {
  const buttonRef = useRef<HTMLButtonElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)

  useEffect(() => {
    const button = buttonRef.current
    const canvas = canvasRef.current
    if (button === null || canvas === null) return
    let cancelled = false
    let task: RenderTask | null = null
    const observer = new IntersectionObserver((entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return
      observer.disconnect()
      void (async () => {
        try {
          const page = await doc.getPage(pageNumber)
          if (cancelled) return
          const base = page.getViewport({ scale: 1 })
          const viewport = page.getViewport({ scale: THUMB_WIDTH_PX / base.width })
          const ratio = window.devicePixelRatio || 1
          canvas.width = Math.max(1, Math.floor(viewport.width * ratio))
          canvas.height = Math.max(1, Math.floor(viewport.height * ratio))
          canvas.style.width = `${viewport.width}px`
          canvas.style.height = `${viewport.height}px`
          task = page.render({
            canvas,
            viewport,
            transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : undefined,
          })
          await task.promise
        } catch {
          // 取消或单页坏了不拖垮侧栏
        }
      })()
    })
    observer.observe(button)
    return () => {
      cancelled = true
      observer.disconnect()
      task?.cancel()
    }
  }, [doc, pageNumber])

  return (
    <button
      ref={buttonRef}
      type="button"
      onClick={() => onSelect(pageNumber)}
      aria-label={`第 ${pageNumber} 页`}
      aria-current={current ? 'page' : undefined}
      title={`第 ${pageNumber} 页`}
      className="flex w-full flex-col items-center gap-1 rounded-sm p-1 text-xs outline-none transition-colors hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring aria-current:bg-accent"
    >
      <canvas ref={canvasRef} className="block shadow-sm" />
      <span className="text-muted-foreground">{pageNumber}</span>
    </button>
  )
}

export function PdfViewer({ filePath }: { filePath: string }) {
  const [doc, setDoc] = useState<PDFDocumentProxy | null>(null)
  const [failure, setFailure] = useState<string | null>(null)
  const [numPages, setNumPages] = useState(0)
  const [page, setPage] = useState(1)
  const [zoom, setZoom] = useState<'width' | 'page' | number>('width')
  const [rotation, setRotation] = useState(0)
  const [thumbsOpen, setThumbsOpen] = useState(true)
  const [stageSize, setStageSize] = useState({ width: 0, height: 0 })
  const [pageBox, setPageBox] = useState({ width: 0, height: 0, scale: 1 })
  const [renderError, setRenderError] = useState<string | null>(null)
  const [pageDraft, setPageDraft] = useState<string | null>(null)
  const [moreOpen, setMoreOpen] = useState(false)
  const stageRef = useRef<HTMLDivElement>(null)
  const pageRef = useRef<HTMLDivElement>(null)
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const textLayerRef = useRef<HTMLDivElement>(null)
  /** 滚轮回调要读最新缩放：不随每次缩放重挂监听 */
  const zoomRef = useRef<{ zoom: 'width' | 'page' | number; scale: number }>({ zoom, scale: 1 })
  zoomRef.current = { zoom, scale: pageBox.scale }

  // 文档加载：取字节 → getDocument → 交回 doc；卸载时销毁加载任务与文档
  useEffect(() => {
    let cancelled = false
    let loading: ReturnType<typeof pdfjs.getDocument> | null = null
    void (async () => {
      try {
        const response = await fetch(fileUrl(filePath))
        if (!response.ok) throw new Error(`HTTP ${response.status}`)
        const data = new Uint8Array(await response.arrayBuffer())
        if (cancelled) return
        pdfWorkerPort()
        loading = pdfjs.getDocument({
          data,
          useWorkerFetch: false,
          BinaryDataFactory: BundledBinaryDataFactory,
          enableXfa: false,
        })
        const document = await loading.promise
        if (cancelled) {
          void loading.destroy().catch(() => {})
          return
        }
        setDoc(document)
        setNumPages(document.numPages)
        setPage(1)
      } catch (error) {
        if (cancelled) return
        if (error instanceof Error && error.name === 'PasswordException') {
          setFailure('受密码保护，暂不支持')
          return
        }
        setFailure(`打不开「${fileBaseName(filePath)}」：${error instanceof Error ? error.message : String(error)}`)
      }
    })()
    return () => {
      cancelled = true
      void loading?.destroy().catch(() => {})
    }
  }, [filePath])

  // 舞台尺寸：适应宽度 / 适合页按它算；ResizeObserver 一挂上就先送一次当前尺寸
  useEffect(() => {
    const element = stageRef.current
    if (element === null) return
    const observer = new ResizeObserver(() => {
      setStageSize({ width: element.clientWidth, height: element.clientHeight })
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [doc])

  // 渲染当前页：canvas 按设备像素比铺满，文本层随后叠上
  useEffect(() => {
    const document = doc
    const canvas = canvasRef.current
    const textContainer = textLayerRef.current
    const stage = stageRef.current
    const frame = pageRef.current
    if (document === null || canvas === null || textContainer === null || stage === null || frame === null) {
      return
    }
    let cancelled = false
    let task: RenderTask | null = null
    let layer: InstanceType<typeof pdfjs.TextLayer> | null = null
    void (async () => {
      try {
        const pdfPage = await document.getPage(page)
        if (cancelled) return
        setRenderError(null)
        const totalRotation = (pdfPage.rotate + rotation) % 360
        const base = pdfPage.getViewport({ scale: 1, rotation: totalRotation })
        const availableWidth = Math.max(1, stage.clientWidth - PAGE_MARGIN_PX * 2)
        const availableHeight = Math.max(1, stage.clientHeight - PAGE_MARGIN_PX * 2)
        const scale =
          zoom === 'width'
            ? availableWidth / base.width
            : zoom === 'page'
              ? Math.min(availableWidth / base.width, availableHeight / base.height)
              : (zoom / 100) * CSS_UNITS
        const viewport = pdfPage.getViewport({ scale, rotation: totalRotation })
        frame.style.setProperty('--scale-factor', String(scale))
        setPageBox({ width: viewport.width, height: viewport.height, scale })
        const ratio = window.devicePixelRatio || 1
        canvas.width = Math.max(1, Math.floor(viewport.width * ratio))
        canvas.height = Math.max(1, Math.floor(viewport.height * ratio))
        canvas.style.width = `${viewport.width}px`
        canvas.style.height = `${viewport.height}px`
        task = pdfPage.render({
          canvas,
          viewport,
          transform: ratio !== 1 ? [ratio, 0, 0, ratio, 0, 0] : undefined,
        })
        await task.promise
        if (cancelled) return
        const textContent = await pdfPage.getTextContent()
        if (cancelled) return
        textContainer.replaceChildren()
        layer = new pdfjs.TextLayer({ textContentSource: textContent, container: textContainer, viewport })
        await layer.render()
      } catch (error) {
        if (cancelled) return
        if (error instanceof Error && (error.name === 'RenderingCancelledException' || error.name === 'AbortException')) {
          return
        }
        setRenderError(error instanceof Error ? error.message : String(error))
      }
    })()
    return () => {
      cancelled = true
      task?.cancel()
      layer?.cancel()
    }
  }, [doc, page, zoom, rotation, stageSize.width, stageSize.height])

  // Ctrl/Cmd + 滚轮缩放：React 的 onWheel 是 passive，preventDefault 不生效，挂原生非 passive 监听
  useEffect(() => {
    const stage = stageRef.current
    if (stage === null) return
    const onWheel = (event: WheelEvent): void => {
      if (!event.ctrlKey && !event.metaKey) return
      event.preventDefault()
      const current = zoomRef.current
      const percent =
        typeof current.zoom === 'number' ? current.zoom : (current.scale / CSS_UNITS) * 100
      setZoom(clampZoomPercent(event.deltaY < 0 ? percent * ZOOM_STEP : percent / ZOOM_STEP))
    }
    stage.addEventListener('wheel', onWheel, { passive: false })
    return () => stage.removeEventListener('wheel', onWheel)
  }, [doc])

  const effectivePercent =
    typeof zoom === 'number' ? zoom : Math.round((pageBox.scale / CSS_UNITS) * 100)

  const stepZoom = (direction: 1 | -1): void => {
    setZoom(
      clampZoomPercent(direction === 1 ? effectivePercent * ZOOM_STEP : effectivePercent / ZOOM_STEP),
    )
  }

  const goToPage = (target: number): void => {
    if (numPages === 0) return
    setPage(Math.min(numPages, Math.max(1, target)))
    setPageDraft(null)
    stageRef.current?.scrollTo({ top: 0 })
  }

  const commitPageDraft = (): void => {
    const parsed = Number.parseInt(pageDraft ?? String(page), 10)
    if (Number.isFinite(parsed)) goToPage(parsed)
    else setPageDraft(null)
  }

  return (
    <div className="wem-pdf flex h-full min-h-0 flex-col">
      <div className="flex h-7 shrink-0 items-center gap-1 bg-muted/30 px-2 text-xs text-muted-foreground">
        <IconButton aria-label="上一页" title="上一页" disabled={page <= 1} onClick={() => goToPage(page - 1)}>
          <ChevronLeft aria-hidden="true" />
        </IconButton>
        <input
          aria-label="页码"
          type="text"
          inputMode="numeric"
          value={pageDraft ?? String(page)}
          onChange={(event) => setPageDraft(event.target.value)}
          onFocus={(event) => event.currentTarget.select()}
          onBlur={commitPageDraft}
          onKeyDown={(event) => {
            if (event.key === 'Enter') commitPageDraft()
            if (event.key === 'Escape') setPageDraft(null)
          }}
          className="h-5 w-9 rounded-sm border border-border bg-transparent px-1 text-center text-xs text-foreground outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/25"
        />
        <span className="tabular-nums">/ {numPages || '…'}</span>
        <IconButton
          aria-label="下一页"
          title="下一页"
          disabled={numPages === 0 || page >= numPages}
          onClick={() => goToPage(page + 1)}
        >
          <ChevronRight aria-hidden="true" />
        </IconButton>
        <span className="min-w-0 flex-1" />
        <IconButton aria-label="缩小" title="缩小（Ctrl+滚轮）" onClick={() => stepZoom(-1)}>
          <ZoomOut aria-hidden="true" />
        </IconButton>
        <span className="w-10 text-right tabular-nums">{numPages === 0 ? '…' : `${effectivePercent}%`}</span>
        <IconButton aria-label="放大" title="放大（Ctrl+滚轮）" onClick={() => stepZoom(1)}>
          <ZoomIn aria-hidden="true" />
        </IconButton>
        <Popover open={moreOpen} onOpenChange={setMoreOpen}>
          <PopoverTrigger
            aria-label="更多"
            title="更多"
            aria-expanded={moreOpen}
            className="flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/30"
          >
            <MoreHorizontal className="size-4" aria-hidden="true" />
          </PopoverTrigger>
          <PopoverContent align="end" className="w-40 gap-0 p-1">
            <Button
              variant="ghost"
              size="xs"
              className="w-full justify-start gap-2 px-2 text-xs font-normal"
              aria-pressed={thumbsOpen}
              onClick={() => {
                setThumbsOpen((open) => !open)
                setMoreOpen(false)
              }}
            >
              <PanelLeft aria-hidden="true" /> {thumbsOpen ? '隐藏缩略图' : '显示缩略图'}
            </Button>
            <Button
              variant="ghost"
              size="xs"
              className="w-full justify-start gap-2 px-2 text-xs font-normal"
              onClick={() => {
                setZoom('width')
                setMoreOpen(false)
              }}
            >
              <MoveHorizontal aria-hidden="true" /> 适合宽度
            </Button>
            <Button
              variant="ghost"
              size="xs"
              className="w-full justify-start gap-2 px-2 text-xs font-normal"
              onClick={() => {
                setZoom('page')
                setMoreOpen(false)
              }}
            >
              <Scan aria-hidden="true" /> 适合整页
            </Button>
            <Button
              variant="ghost"
              size="xs"
              className="w-full justify-start gap-2 px-2 text-xs font-normal"
              onClick={() => {
                setZoom(100)
                setMoreOpen(false)
              }}
            >
              <Square aria-hidden="true" /> 原始大小（100%）
            </Button>
            <Button
              variant="ghost"
              size="xs"
              className="w-full justify-start gap-2 px-2 text-xs font-normal"
              onClick={() => {
                setRotation((angle) => (angle + 90) % 360)
                setMoreOpen(false)
              }}
            >
              <RotateCw aria-hidden="true" /> 旋转 90°
            </Button>
          </PopoverContent>
        </Popover>
      </div>

      {failure !== null ? (
        <div className="flex flex-1 items-center justify-center p-6 text-center">
          <p className="text-sm break-all text-foreground">{failure}</p>
        </div>
      ) : doc === null ? (
        <SkeletonList rows={10} className="p-3" />
      ) : (
        <div className="flex min-h-0 flex-1">
          {thumbsOpen && (
            <nav
              aria-label="页面缩略图"
              className="flex w-28 shrink-0 flex-col gap-2 overflow-y-auto bg-muted/20 p-2"
            >
              {Array.from({ length: numPages }, (_, index) => (
                <PdfThumb
                  key={index + 1}
                  doc={doc}
                  pageNumber={index + 1}
                  current={page === index + 1}
                  onSelect={goToPage}
                />
              ))}
            </nav>
          )}
          <div ref={stageRef} className="min-h-0 flex-1 overflow-auto bg-muted/30 p-4">
            <div
              ref={pageRef}
              className="wem-pdf-page relative mx-auto bg-surface-raised shadow-md"
              style={
                {
                  width: pageBox.width,
                  height: pageBox.height,
                  '--scale-factor': pageBox.scale,
                } as CSSProperties
              }
            >
              <canvas ref={canvasRef} className="block" />
              <div ref={textLayerRef} className="textLayer" />
            </div>
            {renderError !== null && (
              <p className="mt-2 text-center text-xs text-danger">这一页没画出来：{renderError}</p>
            )}
          </div>
        </div>
      )}
    </div>
  )
}
