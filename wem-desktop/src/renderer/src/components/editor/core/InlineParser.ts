/**
 * 行内格式的 DOM 一侧：把 contentEditable 里的 DOM 写回 markdown、套/去格式、整段清洗，
 * 以及 KaTeX 的三处渲染（行内、单个公式、块级公式）。
 *
 * 文本和 HTML 之间的互转（行内 markdown → HTML、地址协议白名单）是纯字符串的事，在 inlineMarkdown。
 */

import katex from 'katex'
import 'katex/dist/katex.min.css'

// ─── KaTeX rendering ───

/** Render all un-rendered inline-math spans with KaTeX */
export function renderMathInElement(el: HTMLElement): void {
  el.querySelectorAll('.inline-math:not([data-render="true"])').forEach((node) => {
    const span = node as HTMLElement
    const latex = span.textContent || ''
    if (!latex) return
    span.setAttribute('data-content', latex)
    try {
      katex.render(latex, span, { throwOnError: false })
      span.setAttribute('data-render', 'true')
      span.setAttribute('contenteditable', 'false')
    } catch {
      // keep text content as fallback
    }
  })
}

// ─── DOM → Markdown ───

/** Map <b>→strong, <i>→em so nested detection is consistent */
function canonicalTag(tag: string, className?: string): string {
  if (tag === 'b') return 'strong'
  if (tag === 'i') return 'em'
  if (tag === 'span' && className === 'inline-math') return 'inline-math'
  return tag
}

/** Serialize an element's DOM tree back to inline markdown */
export function domToMarkdown(el: HTMLElement, parentCanonical?: string): string {
  // Fast path: plain text only (no inline elements) — avoids DOM walk on every keystroke
  if (el.childElementCount === 0) return el.textContent || ''
  // 聚焦的空块里浏览器垫一个 br 撑住行高，它不是内容
  if (el.childNodes.length === 1 && el.firstChild?.nodeName === 'BR') return ''

  let out = ''
  for (const child of el.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      out += child.textContent || ''
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      const ce = child as HTMLElement
      const tag = ce.tagName.toLowerCase()

      // 软换行：br 是一个换行；浏览器插进来的 div（带换行的 insertText）一行算一个换行
      if (tag === 'br') {
        out += '\n'
        continue
      }
      if (tag === 'div' || tag === 'p') {
        if (out && !out.endsWith('\n')) out += '\n'
        out += domToMarkdown(ce, parentCanonical)
        continue
      }

      const cls = ce.className || undefined
      const canonical = canonicalTag(tag, cls)

      // 链接的地址在属性里。文字被删光的链接没有意义，不留
      if (tag === 'span' && ce.getAttribute('data-type') === 'link') {
        const text = domToMarkdown(ce, 'link')
        if (text.trim()) out += `[${text}](${ce.getAttribute('data-href') ?? ''})`
        continue
      }

      // inline-math: read LaTeX from data-content, skip DOM walk
      if (canonical === 'inline-math') {
        if (canonical === parentCanonical) continue
        out += `$${ce.getAttribute('data-content') ?? ce.textContent ?? ''}$`
        continue
      }

      const inner = domToMarkdown(ce, canonical)

      if (canonical === parentCanonical && ['strong', 'em', 'u', 'code', 'mark', 'del'].includes(canonical)) {
        out += inner
        continue
      }

      switch (canonical) {
        case 'strong': out += `**${inner}**`; break
        case 'em':     out += `*${inner}*`; break
        case 'code':   out += `\`${inner}\``; break
        case 'mark':   out += `==${inner}==`; break
        case 'u':      out += `++${inner}++`; break
        case 'del':    out += `~~${inner}~~`; break
        default: out += inner; break
      }
    }
  }
  return out
}

// ─── DOM text range operations ───

/** Remove characters at [start, end) text-offset range, preserving DOM structure */
export function removeTextRange(el: HTMLElement, start: number, end: number): void {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT)
  let current = 0
  const edits: { node: Text; s: number; e: number }[] = []

  let textNode: Text | null
  while ((textNode = walker.nextNode() as Text | null)) {
    const len = textNode.textContent?.length ?? 0
    const nodeEnd = current + len
    if (nodeEnd > start && current < end) {
      edits.push({
        node: textNode,
        s: Math.max(0, start - current),
        e: Math.min(len, end - current),
      })
    }
    current += len
    if (current >= end) break
  }

  for (const { node, s, e } of edits) {
    const t = node.textContent || ''
    node.textContent = t.slice(0, s) + t.slice(e)
  }
  el.normalize()
}

// ─── DOM normalization ───

/**
 * Flatten nested same-type inline elements and merge adjacent siblings.
 * Called after format operations to keep the DOM clean.
 *
 * e.g. <strong><b>x</b></strong> → <strong>x</strong>
 *      <strong>a</strong><strong>b</strong> → <strong>ab</strong>
 */
export function normalizeInline(root: HTMLElement): void {
  // 1. Flatten nested same-canonical-type: <strong><b>x</b></strong> → <strong>x</strong>
  const nested = root.querySelectorAll(
    'strong strong, strong b, b strong, b b, em em, em i, i em, i i, u u, code code, mark mark, del del, del s, s del, s s',
  )
  nested.forEach((inner) => {
    const parent = inner.parentNode!
    while (inner.firstChild) parent.insertBefore(inner.firstChild, inner)
    parent.removeChild(inner)
  })

  // Flatten nested .inline-math
  root.querySelectorAll('.inline-math .inline-math').forEach((inner) => {
    const parent = inner.parentNode!
    while (inner.firstChild) parent.insertBefore(inner.firstChild, inner)
    parent.removeChild(inner)
  })

  // 2. Merge directly-adjacent same-tag siblings (no text node between them)
  const tags = ['strong', 'b', 'em', 'i', 'u', 'code', 'mark', 'del', 's']
  for (const tag of tags) {
    root.querySelectorAll(tag).forEach((el) => {
      const next = el.nextSibling
      if (next && next.nodeType === Node.ELEMENT_NODE && (next as HTMLElement).tagName.toLowerCase() === tag) {
        while (next.firstChild) el.appendChild(next.firstChild)
        next.remove()
      }
    })
  }
}

// ─── Inline format toggle helpers ───

/** Wrap/unwrap selection in an inline element (for code, highlight, math) */
export function toggleInlineWrap(el: HTMLElement, tagName: string, className?: string): void {
  const sel = window.getSelection()
  if (!sel || sel.rangeCount === 0) return

  const range = sel.getRangeAt(0)
  if (range.collapsed) return

  const canonical = canonicalTag(tagName, className)

  // Check if selection is inside a same-type wrapper → unwrap (full or partial)
  let wrapperNode: HTMLElement | null = null
  let node: Node | null = range.commonAncestorContainer
  while (node && node !== el) {
    if (node.nodeType === Node.ELEMENT_NODE) {
      const elem = node as HTMLElement
      if (canonicalTag(elem.tagName.toLowerCase(), elem.className || undefined) === canonical) {
        wrapperNode = elem
        break
      }
    }
    node = node.parentNode
  }

  if (wrapperNode) {
    const parent = wrapperNode.parentNode!

    // Extract content after selection end (still inside wrapper)
    const afterRange = document.createRange()
    afterRange.setStart(range.endContainer, range.endOffset)
    afterRange.setEndAfter(wrapperNode.lastChild || wrapperNode)
    const afterFrag = afterRange.extractContents()

    // Extract content before selection start (still inside wrapper)
    const beforeRange = document.createRange()
    beforeRange.setStartBefore(wrapperNode.firstChild || wrapperNode)
    beforeRange.setEnd(range.startContainer, range.startOffset)
    const beforeFrag = beforeRange.extractContents()

    // Build replacement: [wrapped-before] [selected-text] [wrapped-after]
    const frag = document.createDocumentFragment()

    if (beforeFrag.firstChild) {
      const beforeEl = wrapperNode.cloneNode(false) as HTMLElement
      beforeEl.appendChild(beforeFrag)
      frag.appendChild(beforeEl)
    }

    // Selected content (unwrapped)
    while (wrapperNode.firstChild) frag.appendChild(wrapperNode.firstChild)

    if (afterFrag.firstChild) {
      const afterEl = wrapperNode.cloneNode(false) as HTMLElement
      afterEl.appendChild(afterFrag)
      frag.appendChild(afterEl)
    }

    parent.replaceChild(frag, wrapperNode)
    normalizeInline(el)
    return
  }

  // Wrap selection
  const wrapper = document.createElement(tagName)
  if (className) wrapper.className = className
  try {
    range.surroundContents(wrapper)
  } catch {
    const fragment = range.extractContents()
    wrapper.appendChild(fragment)
    range.insertNode(wrapper)
  }

  // Code and math are literal — strip any inner formatting
  if (canonical === 'code' || canonical === 'inline-math') {
    wrapper.querySelectorAll('strong,b,em,i,u,mark,code').forEach((inner) => {
      if (inner === wrapper) return
      const p = inner.parentNode!
      while (inner.firstChild) p.insertBefore(inner.firstChild, inner)
      p.removeChild(inner)
    })
  }

  normalizeInline(el)
}

/**
 * 把选中的文字包成链接；选区已经在一个链接里，就改那个链接的地址。
 * 链接在 DOM 里是 span[data-type=link][data-href]，domToMarkdown 把它写回 `[文字](地址)`。
 */
export function wrapLink(el: HTMLElement, href: string): void {
  const sel = window.getSelection()
  if (!sel || sel.rangeCount === 0) return
  const range = sel.getRangeAt(0)
  if (range.collapsed) return

  let node: Node | null = range.commonAncestorContainer
  while (node && node !== el) {
    if (node.nodeType === Node.ELEMENT_NODE && (node as HTMLElement).getAttribute('data-type') === 'link') {
      ;(node as HTMLElement).setAttribute('data-href', href)
      return
    }
    node = node.parentNode
  }

  const span = document.createElement('span')
  span.setAttribute('data-type', 'link')
  span.setAttribute('data-href', href)
  span.appendChild(range.extractContents())
  range.insertNode(span)
  sel.removeAllRanges()
  const after = document.createRange()
  after.selectNodeContents(span)
  sel.addRange(after)
  normalizeInline(el)
}

/** Remove all inline formatting from the selection, leaving plain text */
export function removeAllFormats(el: HTMLElement): void {
  // Unwrap all known inline format elements
  const selectors = 'strong,b,em,i,u,mark,code,span.inline-math,span[data-type="inline-math"]'
  el.querySelectorAll(selectors).forEach((inner) => {
    const parent = inner.parentNode!
    const latex = (inner as HTMLElement).getAttribute('data-content')
    if (latex) {
      parent.replaceChild(document.createTextNode(latex), inner)
    } else {
      while (inner.firstChild) parent.insertBefore(inner.firstChild, inner)
      parent.removeChild(inner)
    }
  })
}

// ─── Shared DOM utilities ───

/** Re-render a single inline-math element with updated LaTeX source */
export function renderMathSpan(el: HTMLElement, latex: string): void {
  if (!el.parentElement) return
  if (latex) {
    el.setAttribute('data-content', latex)
    try {
      katex.render(latex, el, { throwOnError: false })
      el.setAttribute('data-render', 'true')
    } catch {
      el.textContent = latex
    }
  } else {
    el.parentElement.replaceChild(document.createTextNode(''), el)
  }
}

/** 块级公式画进 el。源码有问题时 KaTeX 自己画红字；它仍然抛出来的（选项不合法这类）才退回源码 */
export function renderDisplayMath(el: HTMLElement, source: string): void {
  try {
    katex.render(source, el, { displayMode: true, throwOnError: false })
  } catch {
    el.textContent = source
  }
}

/** Walk up from element to find the nearest scrollable parent */
export function findScrollParent(el: HTMLElement): HTMLElement | null {
  let parent = el.parentElement
  while (parent) {
    const { overflowY } = getComputedStyle(parent)
    if (overflowY === 'auto' || overflowY === 'scroll') return parent
    parent = parent.parentElement
  }
  return null
}
