/**
 * IME 组合态：编辑器里有一段正在拼的字还没上屏（compositionstart 到 compositionend 之间）。
 * 放模块级，因为 useTextBlock 的事件处理和 WemEditor 的外部同步（isClean）要看同一个事实：
 * 拼字期间模型还是旧的，绝不能拿后端快照改 innerHTML，否则拼音串当场被冲掉。
 * 同一刻只有一块在拼；按块记着，块或编辑器卸载时能只清自己那一份。
 */
let composingBlockId: string | null = null

export function beginComposition(blockId: string): void {
  composingBlockId = blockId
}

export function endComposition(blockId: string): void {
  if (composingBlockId === blockId) composingBlockId = null
}

export function isComposing(): boolean {
  return composingBlockId !== null
}

export function resetComposition(): void {
  composingBlockId = null
}