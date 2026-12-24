/**
 * CodeBlock — 基于 CodeMirror 6 的代码块编辑器
 *
 * 设计要点：
 * - 每个 CodeBlock 拥有独立的 CM6 EditorView 实例
 * - 高度随内容自适应（无固定高度滚动）
 * - 语言从 props.language 获取，切换时通过 Compartment 动态更新
 * - 内容变更通过 updateListener → onContentChange 同步到 Wem block 系统
 * - 外部内容变更（如 undo/redo）通过 dispatch 同步到 CM6
 *
 * 键盘集成：
 * - ArrowUp 在第一行第一列 → focus-previous
 * - ArrowDown 在最后一行末尾 → focus-next
 * - Backspace 在空块 → convert-block to paragraph
 * - Tab / Shift+Tab → 缩进/反缩进（由 CM6 indentWithTab 处理）
 * - Enter → 由 CM6 自行处理（自动换行，不触发 block split）
 */
import { useEffect, useRef, useCallback, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import { EditorState, Compartment } from '@codemirror/state'
import type { Extension } from '@codemirror/state'
import { EditorView, keymap, placeholder as cmPlaceholder, lineNumbers } from '@codemirror/view'
import { indentWithTab } from '@codemirror/commands'
import { syntaxHighlighting, bracketMatching } from '@codemirror/language'
import { classHighlighter } from '@lezer/highlight'
import { closeBrackets, closeBracketsKeymap } from '@codemirror/autocomplete'

import type { BlockNodeView } from '@/api/generated/BlockNodeView'
import { useSettingsStore } from '@/stores/settingsStore'
import type { BlockAction } from '../core/actions'
import { codeLanguage } from '../core/node'
import { wemCmTheme, wemCmHighlight } from './codeblock/cm6-theme'
import { getLanguageExtension, getLanguageDisplayName, LANGUAGE_OPTIONS } from './codeblock/cm6-languages'

// ── Compartment：允许运行时替换的扩展槽 ──
const languageCompartment = new Compartment()
const readonlyCompartment = new Compartment()
const placeholderCompartment = new Compartment()
const wrapCompartment = new Compartment()

// ── 实例级同步标记：避免 updateListener 回调与外部同步形成循环 ──
const syncingViews = new WeakSet<EditorView>()

// ── 所有实例共用的静态扩展：扩展对象不可变，可以跨 EditorView 共用，每建一个实例不必重建一遍 ──
const sharedExtensions: Extension[] = [
  // ── 语言感知 ──
  bracketMatching(),
  closeBrackets(),

  // ── 行号 ──
  lineNumbers(),

  // ── 主题与高亮 ──
  wemCmTheme,
  wemCmHighlight,
  syntaxHighlighting(classHighlighter),
]

// ── Props ──

interface CodeBlockProps {
  block: BlockNodeView
  readonly: boolean
  placeholder?: string
  onContentChange: (blockId: string, content: string) => void
  onAction: (action: BlockAction) => void
}

// ── 组件 ──

export function CodeBlock({
  block,
  readonly,
  placeholder,
  onContentChange,
  onAction,
}: CodeBlockProps) {
  const containerRef = useRef<HTMLDivElement>(null)
  const viewRef = useRef<EditorView | null>(null)
  const codeBlockWrap = useSettingsStore((state) => state.settings.editor.codeBlockWrap)

  // ── 折叠状态 ──
  const [collapsed, setCollapsed] = useState(false)

  // 稳定的回调引用：避免闭包陷阱导致 CM6 扩展重建
  const onContentChangeRef = useRef(onContentChange)
  onContentChangeRef.current = onContentChange

  const onActionRef = useRef(onAction)
  onActionRef.current = onAction

  const blockIdRef = useRef(block.id)
  blockIdRef.current = block.id

  // 追踪最近通过 updateListener 上报的内容，用于区分"自身编辑回声"和"外部变更"
  const lastReportedRef = useRef<string | null>(null)

  const language = codeLanguage(block)
  const content = block.content ?? ''
  const placeholderText = placeholder || '输入代码…'

  // 建实例时 state 里已经带着当下的 language / readonly / wrap / placeholder：
  // 下面四个「切换」effect 挂载那一下也会跑，值没变就别 dispatch —— 一次 dispatch 就是一次完整
  // update + 重新量高，全篇的代码块都这么白来一遍会把打开文档的时间拖长
  const appliedRef = useRef({ language, readonly, wrap: codeBlockWrap, placeholderText })

  // 统计行数（用于折叠提示）
  const lineCount = content ? content.split('\n').length : 0

  // ── 初始化 CM6 EditorView（block.id 变化时重建） ──
  useEffect(() => {
    const container = containerRef.current
    if (!container) return

    // 清理旧实例（严格模式下 effect 会执行两次）
    if (viewRef.current) {
      syncingViews.delete(viewRef.current)
      viewRef.current.destroy()
      viewRef.current = null
    }

    const view = new EditorView({
      state: buildState({
        doc: content,
        language,
        readonly,
        placeholderText,
        wrap: codeBlockWrap,
        onContentChangeRef,
        onActionRef,
        blockIdRef,
        lastReportedRef,
      }),
      parent: container,
    })

    appliedRef.current = { language, readonly, wrap: codeBlockWrap, placeholderText }
    viewRef.current = view

    return () => {
      syncingViews.delete(view)
      view.destroy()
      viewRef.current = null
    }
    // 仅 block.id 变化时重建实例；其他 props 通过 compartment 动态更新
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [block.id])

  // ── 外部内容同步：block.content 变更且非自身编辑触发 ──
  useEffect(() => {
    const view = viewRef.current
    if (!view) return
    if (syncingViews.has(view)) return

    const currentText = view.state.doc.toString()
    if (currentText === content) return
    // 跳过自身编辑的回声（rAF 批量更新可能滞后于新的输入）
    if (content === lastReportedRef.current) return

    syncingViews.add(view)
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: content },
    })
    // dispatch 是同步的，执行完后即可移除标记
    syncingViews.delete(view)
  }, [content])

  // ── 语言切换 ──
  useEffect(() => {
    const view = viewRef.current
    if (!view) return
    if (appliedRef.current.language === language) return
    appliedRef.current.language = language
    view.dispatch({
      effects: languageCompartment.reconfigure(getLanguageExtension(language)),
    })
  }, [language])

  // ── readonly 切换 ──
  useEffect(() => {
    const view = viewRef.current
    if (!view) return
    if (appliedRef.current.readonly === readonly) return
    appliedRef.current.readonly = readonly
    view.dispatch({
      effects: readonlyCompartment.reconfigure(EditorState.readOnly.of(readonly)),
    })
  }, [readonly])

  // ── 自动换行切换 ──
  useEffect(() => {
    const view = viewRef.current
    if (!view) return
    if (appliedRef.current.wrap === codeBlockWrap) return
    appliedRef.current.wrap = codeBlockWrap
    view.dispatch({
      effects: wrapCompartment.reconfigure(
        codeBlockWrap ? EditorView.lineWrapping : [],
      ),
    })
  }, [codeBlockWrap])

  // ── placeholder 切换 ──
  useEffect(() => {
    const view = viewRef.current
    if (!view) return
    if (appliedRef.current.placeholderText === placeholderText) return
    appliedRef.current.placeholderText = placeholderText
    view.dispatch({
      effects: placeholderCompartment.reconfigure(cmPlaceholder(placeholderText)),
    })
  }, [placeholderText])

  // ── 语言切换：更新 props.language 并同步到后端 ──
  const handleLanguageChange = useCallback(
    (e: React.ChangeEvent<HTMLSelectElement>) => {
      const newLang = e.target.value
      onActionRef.current({
        type: 'convert-block',
        blockId: blockIdRef.current,
        content: viewRef.current?.state.doc.toString() ?? '',
        blockType: 'code_block',
        props: { language: newLang },
      })
    },
    [],
  )

  const displayName = getLanguageDisplayName(language)

  return (
    <div className={`wem-codeblock${collapsed ? ' wem-codeblock-collapsed' : ''}`}>
      <div className="wem-codeblock-header">
        {/* 左侧：折叠按钮 + 语言标签（折叠时） */}
        {collapsed && (
          <span className="wem-codeblock-lang-label">{displayName}</span>
        )}
        {/* 右侧：折叠按钮 + 语言选择 */}
        <button
          className="wem-codeblock-collapse-btn"
          onClick={() => setCollapsed((c) => !c)}
          title={collapsed ? '展开代码块' : '折叠代码块'}
          tabIndex={-1}
        >
          <ChevronRight className={`wem-collapse-arrow${collapsed ? ' collapsed' : ''} h-3 w-3`} />
        </button>
        {!collapsed && !readonly ? (
          <select
            className="wem-codeblock-lang-select"
            value={language || 'text'}
            onChange={handleLanguageChange}
            tabIndex={-1}
          >
            {LANGUAGE_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        ) : !collapsed && readonly ? (
          <span className="wem-codeblock-lang-label">{displayName}</span>
        ) : null}
        {collapsed && lineCount > 0 && (
          <span className="wem-codeblock-collapse-hint">{lineCount} 行</span>
        )}
      </div>
      <div ref={containerRef} className="wem-codeblock-editor" />
    </div>
  )
}

// ── 构建 EditorState ──

interface BuildStateOptions {
  doc: string
  language: string
  readonly: boolean
  placeholderText: string
  wrap: boolean
  onContentChangeRef: React.MutableRefObject<(blockId: string, content: string) => void>
  onActionRef: React.MutableRefObject<(action: BlockAction) => void>
  blockIdRef: React.MutableRefObject<string>
  lastReportedRef: React.MutableRefObject<string | null>
}

function buildState({
  doc,
  language,
  readonly,
  placeholderText,
  wrap,
  onContentChangeRef,
  onActionRef,
  blockIdRef,
  lastReportedRef,
}: BuildStateOptions): EditorState {
  const extensions: Extension[] = [
    ...sharedExtensions,

    // ── Compartments（运行时可替换） ──
    languageCompartment.of(getLanguageExtension(language)),
    readonlyCompartment.of(EditorState.readOnly.of(readonly)),
    placeholderCompartment.of(cmPlaceholder(placeholderText)),
    wrapCompartment.of(wrap ? EditorView.lineWrapping : []),

    // ── 键映射 ──
    // 只放用得上的：撤销 / 查找走的是编辑器自己的撤销栈和搜索面板（根节点上统一拦键），
    // CodeMirror 自己的 history 和 search 没有配进来，对应的键映射也就没有可做的事
    keymap.of([
      ...closeBracketsKeymap,
      indentWithTab,
      // ── 块边界导航 ──
      {
        key: 'Mod-Enter',
        run: (view) => {
          onActionRef.current({
            type: 'exit-code-block',
            blockId: blockIdRef.current,
            content: view.state.doc.toString(),
          })
          return true
        },
      },
      {
        key: 'ArrowUp',
        run: (view) => {
          const pos = view.state.selection.main.head
          const line = view.state.doc.lineAt(pos)
          if (line.number === 1 && pos === line.from) {
            onActionRef.current({ type: 'focus-previous', blockId: blockIdRef.current })
            return true
          }
          return false
        },
      },
      {
        key: 'ArrowDown',
        run: (view) => {
          const pos = view.state.selection.main.head
          const line = view.state.doc.lineAt(pos)
          if (line.number === view.state.doc.lines && pos === line.to) {
            onActionRef.current({ type: 'focus-next', blockId: blockIdRef.current })
            return true
          }
          return false
        },
      },
      {
        key: 'Backspace',
        run: (view) => {
          if (view.state.doc.length === 0) {
            onActionRef.current({
              type: 'convert-block',
              blockId: blockIdRef.current,
              content: '',
              blockType: 'paragraph',
            })
            return true
          }
          return false
        },
      },
    ]),

    // ── 内容变更监听 ──
    EditorView.updateListener.of((update) => {
      if (!update.docChanged) return
      if (syncingViews.has(update.view)) return
      const text = update.state.doc.toString()
      lastReportedRef.current = text
      onContentChangeRef.current(blockIdRef.current, text)
    }),
  ]

  return EditorState.create({ doc, extensions })
}
