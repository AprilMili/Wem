/**
 * IDE 上下文 → 注入段文本：活动文件（选区原文或光标行列）+ 打开的标签
 */

export function renderIdeContext(context: unknown): string {
  const value = context as {
    activeFile?: {
      label: string
      path: string
      selection?: { start: { line: number; character: number } }
      activeSelectionContent?: string
    }
    openTabs?: Array<{ path: string }>
  }
  if (!value.activeFile && !value.openTabs?.length) return ''
  const lines: string[] = []
  if (value.activeFile) {
    lines.push(`active_file: ${value.activeFile.label}`)
    if (value.activeFile.activeSelectionContent?.trim()) {
      lines.push('active_selection:')
      lines.push(value.activeFile.activeSelectionContent)
    } else if (value.activeFile.selection) {
      const start = value.activeFile.selection.start
      lines.push(
        `cursor: ${value.activeFile.path} line ${start.line}, column ${start.character}`,
      )
    }
  }
  if (value.openTabs?.length) {
    lines.push('open_tabs:')
    lines.push(...value.openTabs.slice(0, 100).map((tab) => `- ${tab.path}`))
  }
  return lines.length
    ? `<wem_context source="ide">\n${lines.join('\n')}\n</wem_context>`
    : ''
}