/**
 * Wem CodeMirror 6 主题
 *
 * 布局：.cm-editor height:auto 随内容自适应；.cm-scroller 保留原生 sticky gutter；
 * 水平溢出由 .cm-scroller 的原生 overflow:auto 处理；gutter 的 z-index 盖在 content 上。
 * 颜色全部走 tokens.css 的语法角色与代码底（var(--syntax-*) / var(--code-bg)），
 * 根变量随主题切换，这里不按模式分叉。
 */
import { EditorView } from '@codemirror/view'

export const wemCmTheme = EditorView.theme({
  '&': {
    height: 'auto',
    fontSize: 'inherit',
    backgroundColor: 'transparent',
  },

  '.cm-scroller': {
    fontFamily: 'inherit',
    lineHeight: '1.6',
  },

  '.cm-content': {
    padding: '0',
    caretColor: 'currentColor',
    fontFamily: 'var(--font-mono)',
    fontSize: '0.9em',
    tabSize: '2',
  },

  '.cm-line': {
    padding: '0',
  },

  '.cm-cursor': {
    borderLeftColor: 'currentColor',
    borderLeftWidth: '2px',
  },

  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground': {
    backgroundColor: 'var(--selection)',
  },

  '.cm-gutters': {
    backgroundColor: 'transparent',
    borderRight: 'none',
    color: 'var(--muted-foreground)',
    fontSize: '0.8em',
    minWidth: '2em',
    paddingRight: '8px',
    position: 'sticky',
    left: '0',
    zIndex: '2',
  },

  '.cm-gutter': {
    minWidth: '2em',
  },

  '.cm-lineNumbers .cm-gutterElement': {
    padding: '0 4px 0 8px',
    textAlign: 'right',
  },

  '&.cm-focused': {
    outline: 'none',
  },
})

export const wemCmHighlight = EditorView.baseTheme({
  '.tok-keyword': { color: 'var(--syntax-keyword)' },
  '.tok-string': { color: 'var(--syntax-string)' },
  '.tok-number': { color: 'var(--syntax-number)' },
  '.tok-comment': { color: 'var(--syntax-comment)' },
  '.tok-variableName': { color: 'var(--syntax-variable)' },
  '.tok-typeName': { color: 'var(--syntax-type)' },
  '.tok-propertyName': { color: 'var(--syntax-property)' },
  '.tok-operator': { color: 'var(--syntax-operator)' },
  '.tok-meta': { color: 'var(--syntax-meta)' },
})