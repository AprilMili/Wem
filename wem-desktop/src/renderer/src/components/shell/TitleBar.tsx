/**
 * TitleBar — 自绘标题栏：整条是拖拽区，左边应用标记 + 「Wem」+ 汉堡菜单，右边三个窗口按钮
 *
 * 拖拽靠 -webkit-app-region（app-drag），按钮与菜单标 app-no-drag。Windows / Linux 上拖拽区
 * 的命中测试就是标题栏：拖动、双击最大化由系统做，右键由主进程的 system-context-menu 弹
 * 窗口菜单——鼠标事件根本到不了页面。这里的双击与右键是给 macOS 用的，Windows 上不会再
 * 触发一遍。全屏时整条藏到顶边，鼠标贴到顶才滑出来；macOS 的窗口按钮是系统的红绿灯，
 * 只让位不画。
 * 左上角固定写「Wem」，不随激活的标签变：标签的名字标签上自己写着，标题栏再写一遍是重复。
 */

import { useEffect, useState, type MouseEvent, type ReactNode } from 'react'
import { Menu as MenuIcon, Sparkles } from 'lucide-react'
import { wemBridge } from '@/api/wemBridge'
import type { WindowState } from '@/api/wemBridge'
import { Button } from '@/components/ui/button'

/** 还没从主进程读到状态时按最普通的窗口画，读到了立刻换 */
const UNKNOWN_STATE: WindowState = { maximized: false, fullScreen: false, systemControlsInset: 0 }

function useWindowState(): WindowState {
  const [state, setState] = useState<WindowState>(UNKNOWN_STATE)
  useEffect(() => {
    const bridge = wemBridge()
    if (bridge === null) return
    let alive = true
    const unsubscribe = bridge.window.onState(setState)
    void bridge.window
      .state()
      .then((snapshot) => {
        if (alive) setState(snapshot)
      })
      .catch((error: unknown) => console.warn('[window] 读窗口状态失败：', error))
    return () => {
      alive = false
      unsubscribe()
    }
  }, [])
  return state
}

export function TitleBar() {
  const state = useWindowState()
  const [menuOpen, setMenuOpen] = useState(false)
  const [revealed, setRevealed] = useState(false)
  const bridge = wemBridge()
  // macOS 的菜单在系统菜单栏里，红绿灯是系统的：汉堡与三个按钮都不画，只让位
  const isMac = bridge?.app.platform === 'darwin'
  const fullScreen = state.fullScreen

  const openMenu = async (anchor: HTMLElement): Promise<void> => {
    if (bridge === null) return
    // 菜单弹在标题栏下沿、按钮的左边；坐标要在 await 之前取，事件对象过后就空了
    const rect = anchor.getBoundingClientRect()
    const bar = anchor.closest('.app-drag')?.getBoundingClientRect() ?? rect
    setMenuOpen(true)
    try {
      await bridge.menu.popup('app', { x: rect.left, y: bar.bottom })
    } catch (error) {
      console.warn('[menu] 汉堡菜单弹出失败：', error)
    } finally {
      setMenuOpen(false)
    }
  }

  const onDoubleClick = (event: MouseEvent<HTMLDivElement>): void => {
    // 按钮上的双击是连点，不算「双击标题栏」
    if ((event.target as HTMLElement).closest('button') !== null) return
    void bridge?.window.toggleMaximize()
  }

  const onContextMenu = (event: MouseEvent<HTMLDivElement>): void => {
    event.preventDefault()
    void bridge?.menu.popup('window').catch((error: unknown) => console.warn('[menu] 窗口菜单弹出失败：', error))
  }

  return (
    <div className={fullScreen ? 'fixed inset-x-0 top-0 z-50' : 'shrink-0'}>
      {/* 全屏时顶上留一条感应带：鼠标贴到顶边，标题栏滑出来 */}
      {fullScreen && (
        <div className="app-no-drag absolute inset-x-0 top-0 h-1" onMouseEnter={() => setRevealed(true)} />
      )}
      <div
        onDoubleClick={onDoubleClick}
        onContextMenu={onContextMenu}
        onMouseLeave={() => {
          if (fullScreen) setRevealed(false)
        }}
        style={{ paddingLeft: fullScreen ? 0 : state.systemControlsInset }}
        className={`app-drag flex h-9 items-center bg-surface text-muted-foreground select-none transition-transform duration-(--motion-slow) ${
          fullScreen && !revealed ? '-translate-y-full' : ''
        }`}
      >
        <div className="flex min-w-0 items-center gap-2 pl-3 pr-1">
          <Sparkles className="h-3.5 w-3.5 shrink-0 text-primary" />
          <span className="text-xs">Wem</span>
        </div>
        {!isMac && (
          <Button
            variant="ghost"
            size="icon-xs"
            title="菜单"
            aria-label="菜单"
            onClick={(event) => void openMenu(event.currentTarget)}
            className={`app-no-drag shrink-0 ${menuOpen ? 'bg-accent text-foreground' : 'text-muted-foreground'}`}
          >
            <MenuIcon className="size-3.5" />
          </Button>
        )}
        <div className="flex-1" />
        {!isMac && (
          <div className="app-no-drag flex shrink-0 self-stretch">
            <CaptionButton label="最小化" onClick={() => void bridge?.window.minimize()}>
              <MinimizeGlyph />
            </CaptionButton>
            <CaptionButton
              label={state.maximized ? '还原' : '最大化'}
              onClick={() => void bridge?.window.toggleMaximize()}
            >
              {state.maximized ? <RestoreGlyph /> : <MaximizeGlyph />}
            </CaptionButton>
            <CaptionButton label="关闭" close onClick={() => void bridge?.window.close()}>
              <CloseGlyph />
            </CaptionButton>
          </div>
        )}
      </div>
    </div>
  )
}

/** 标题栏右侧的窗口按钮：Windows 的尺寸（46 宽、通栏高），悬停才显底色；关闭钮悬停用系统的红 */
function CaptionButton({
  label,
  close = false,
  onClick,
  children,
}: {
  label: string
  close?: boolean
  onClick(): void
  children: ReactNode
}) {
  return (
    <button
      title={label}
      aria-label={label}
      onClick={onClick}
      className={`flex h-full w-12 cursor-pointer items-center justify-center outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/70 ${
        close ? 'hover:bg-danger hover:text-danger-foreground' : 'hover:bg-accent/60 hover:text-foreground'
      }`}
    >
      {children}
    </button>
  )
}

// ─── 按钮上的细线图形（10px，与系统的那套一致：最小化是底边一条线）──────

function Glyph({ children }: { children: ReactNode }) {
  return (
    <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" aria-hidden="true">
      {children}
    </svg>
  )
}

function MinimizeGlyph() {
  return (
    <Glyph>
      <path d="M0 5.5h10" />
    </Glyph>
  )
}

function MaximizeGlyph() {
  return (
    <Glyph>
      <rect x="0.5" y="0.5" width="9" height="9" />
    </Glyph>
  )
}

function RestoreGlyph() {
  return (
    <Glyph>
      <path d="M2.5 2.5v-2h7v7h-2" />
      <rect x="0.5" y="2.5" width="7" height="7" />
    </Glyph>
  )
}

function CloseGlyph() {
  return (
    <Glyph>
      <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" />
    </Glyph>
  )
}
