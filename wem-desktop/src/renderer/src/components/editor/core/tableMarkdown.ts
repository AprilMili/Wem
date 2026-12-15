/**
 * Markdown 表格的文本形式：读出单元格和对齐、写回规范形式、认分隔行。
 *
 * 表格块把整张表当一段源码存在正文里，这里的规则是这份源码唯一的读法：粘贴时靠它判断
 * 一段文字是不是表格，表格块自己靠它把正文拆成格子再写回去。
 */

// ─── 列对齐 ──────────────────────────────────────────────────────

export type ColumnAlign = 'left' | 'center' | 'right' | ''

// ─── 读 ──────────────────────────────────────────────────────────

export function parseCells(md: string): string[][] {
  const lines = md.split('\n').filter((l) => l.trim())
  if (lines.length === 0) return [['']]
  const dataLines = lines.filter((l, i) => i !== 1 || !isTableDelimiter(l))
  if (dataLines.length === 0) return [['']]
  return dataLines.map((line) => {
    const trimmed = line.trim()
    const inner = trimmed.startsWith('|') ? trimmed.slice(1) : trimmed
    const content = inner.endsWith('|') ? inner.slice(0, -1) : inner
    return content.split('|').map((c) => c.trim().replace(/<br\s*\/?>/gi, '\n'))
  })
}

export function parseAlignment(md: string): ColumnAlign[] {
  const lines = md.split('\n').filter((l) => l.trim())
  if (lines.length < 2) return []
  const delimiter = lines[1]?.trim()
  if (!isTableDelimiter(delimiter)) return []
  const inner = delimiter.startsWith('|') ? delimiter.slice(1, delimiter.endsWith('|') ? -1 : undefined) : delimiter
  return inner.split('|').map((cell) => {
    const c = cell.trim()
    const left = c.startsWith(':')
    const right = c.endsWith(':')
    if (left && right) return 'center'
    if (right) return 'right'
    if (left) return 'left'
    return ''
  })
}

/** 分隔行：两头都是竖线，每一格只有短横、冒号和空格，短横至少一个（GFM 的规矩） */
export function isTableDelimiter(line: string): boolean {
  const t = line.trim()
  if (!t.startsWith('|') || !t.endsWith('|') || t.length < 3) return false
  const inner = t.slice(1, -1).trim()
  if (!inner) return false
  return inner.split('|').every((cell) => {
    const c = cell.trim()
    return [...c].every((ch) => ch === '-' || ch === ':' || ch === ' ') && [...c].filter((ch) => ch === '-').length >= 1
  })
}

// ─── 写 ──────────────────────────────────────────────────────────

function normalizeCells(cells: string[][]): string[][] {
  const cols = Math.max(...cells.map((r) => r.length), 1)
  return cells.map((r) => { const row = [...r]; while (row.length < cols) row.push(''); return row })
}

export function serializeCells(cells: string[][], aligns: ColumnAlign[]): string {
  if (cells.length === 0) return ''
  const n = normalizeCells(cells)
  const cols = n[0].length
  const w = Array.from({ length: cols }, (_, c) =>
    Math.max(5, ...n.map((r) => r[c].replace(/\n/g, '<br>').length + 2))
  )
  const fmt = (r: string[]) =>
    '| ' + r.map((c, i) => c.replace(/\n/g, '<br>').padEnd(w[i] - 2)).join(' | ') + ' |'
  const delim = '| ' + w.map((v, i) => {
    const a = aligns[i] || ''
    const dash = '-'.repeat(v - 2)
    if (a === 'center') return ':' + dash + ':'
    if (a === 'right') return dash + ':'
    if (a === 'left') return ':' + dash
    return dash
  }).join(' | ') + ' |'
  return [fmt(n[0]), delim, ...n.slice(1).map(fmt)].join('\n')
}

/** 新建表格时的空表：两列，一个表头行 */
export const DEFAULT_TABLE = '| 列 1 | 列 2 |\n|------|-------|\n|      |      |'
