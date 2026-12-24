/**
 * 行内 Markdown 与 HTML 的互转：块正文里存的行内 Markdown 变成 HTML 字符串，以及链接地址的协议白名单。
 *
 * 纯字符串，不碰 DOM 和 KaTeX，所以 node --test 里能跑。编辑器的 contentEditable 和只读块树
 * （components/block）都从这里拿 HTML，两处的行内样式因此是同一套：
 *   **bold**       → <strong>
 *   *italic*       → <em>
 *   `code`         → <code>
 *   $formula$      → <span class="inline-math">  （KaTeX 在挂上 DOM 之后渲染，见 InlineParser）
 *   ==highlight==  → <mark>
 *   ++underline++  → <u>
 *   ~~strike~~     → <del>
 *   [text](url)    → 编辑器里是 <span data-type="link" data-href="url">，别处是 <a>
 *   换行           → <br>（正文里的软换行就是一个换行符）
 *
 * 编辑器的链接不用 <a>：在可编辑区域里，浏览器会给它自己的链接工具条，回车还会接着往下续链接。
 */

// ─── AST ───

export interface InlineNode {
  type: 'text' | 'strong' | 'em' | 'code' | 'math' | 'mark' | 'u' | 'del' | 'link' | 'image' | 'break'
  text?: string
  children?: InlineNode[]
  href?: string
  src?: string
  alt?: string
}

// ─── 地址白名单 ──────────────────────────────────────────────────

// 链接和图片只认这几种协议。别的东西写进地址，显示的时候也只会变成一段文字
const SAFE_HREF = /^(https?:\/\/|mailto:|wem:\/\/)/

export function isSafeHref(href: string): boolean {
  return SAFE_HREF.test(href)
}

// ─── Markdown → AST（编辑器的行内语法）────────────────────────────

const MARKERS: readonly { open: string; type: InlineNode['type']; literal: boolean }[] = [
  { open: '`',  type: 'code',   literal: true  },
  { open: '$',  type: 'math',   literal: true  },
  { open: '**', type: 'strong', literal: false },
  { open: '*',  type: 'em',     literal: false },
  { open: '==', type: 'mark',   literal: false },
  { open: '++', type: 'u',      literal: false },
  { open: '~~', type: 'del',    literal: false },
]

function parseInline(src: string): InlineNode[] {
  const nodes: InlineNode[] = []
  let i = 0

  while (i < src.length) {
    let matched = false

    for (const { open, type, literal } of MARKERS) {
      if (!src.startsWith(open, i)) continue

      const contentStart = i + open.length
      const closePos = src.indexOf(open, contentStart)
      if (closePos === -1 || closePos === contentStart) continue

      const content = src.slice(contentStart, closePos)
      nodes.push(literal ? { type, text: content } : { type, children: parseInline(content) })
      i = closePos + open.length
      matched = true
      break
    }

    // 链接：[文字](地址)。括号里可以套行内格式
    if (!matched && src[i] === '[') {
      const bracket = src.indexOf(']', i + 1)
      if (bracket > i + 1 && src[bracket + 1] === '(') {
        const paren = src.indexOf(')', bracket + 2)
        const href = paren > bracket + 2 ? src.slice(bracket + 2, paren) : ''
        if (isSafeHref(href)) {
          nodes.push({ type: 'link', href, children: parseInline(src.slice(i + 1, bracket)) })
          i = paren + 1
          matched = true
        }
      }
    }

    // 软换行：正文里的换行符就是一个换行，成 break 节点
    if (!matched && src[i] === '\n') {
      nodes.push({ type: 'break' })
      i++
      continue
    }

    if (!matched) {
      const last = nodes[nodes.length - 1]
      if (last?.type === 'text') {
        last.text! += src[i]
      } else {
        nodes.push({ type: 'text', text: src[i] })
      }
      i++
    }
  }

  return nodes
}

// ─── AST → HTML ──────────────────────────────────────────────────

/**
 * 引号也要转义：这段文字会拼进属性的引号里（链接地址、图片地址），不转义就能把属性切断，
 * 塞进别的东西。
 */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;')
}

/** 链接画成什么：编辑器里是带属性的 span，只读的地方是真正的 a */
export type LinkForm = 'span' | 'anchor'

export function renderInlineHtml(nodes: InlineNode[], link: LinkForm = 'span'): string {
  let out = ''
  for (const n of nodes) {
    switch (n.type) {
      case 'text':   out += escapeHtml(n.text ?? ''); break
      case 'break':  out += '<br>'; break
      case 'code':   out += `<code>${escapeHtml(n.text ?? '')}</code>`; break
      case 'math':   out += `<span class="inline-math" data-type="inline-math">${escapeHtml(n.text ?? '')}</span>`; break
      case 'strong': out += `<strong>${renderInlineHtml(n.children ?? [], link)}</strong>`; break
      case 'em':     out += `<em>${renderInlineHtml(n.children ?? [], link)}</em>`; break
      case 'mark':   out += `<mark>${renderInlineHtml(n.children ?? [], link)}</mark>`; break
      case 'u':      out += `<u>${renderInlineHtml(n.children ?? [], link)}</u>`; break
      case 'del':    out += `<del>${renderInlineHtml(n.children ?? [], link)}</del>`; break
      case 'link':
        out += link === 'anchor'
          ? `<a href="${escapeHtml(n.href ?? '')}">${renderInlineHtml(n.children ?? [], link)}</a>`
          : `<span data-type="link" data-href="${escapeHtml(n.href ?? '')}">${renderInlineHtml(n.children ?? [], link)}</span>`
        break
      case 'image':
        out += `<img src="${escapeHtml(n.src ?? '')}" alt="${escapeHtml(n.alt ?? '')}">`
        break
    }
  }
  return out
}

/** 编辑器的行内 Markdown 直接变 HTML（给 contentEditable 设 innerHTML 用） */
export function inlineMarkdownToHtml(src: string): string {
  if (!src) return ''
  return renderInlineHtml(parseInline(src))
}
