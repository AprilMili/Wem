/**
 * 编辑层注入给块渲染器的东西。块的能力开到 editing 时，改自己要走这些回调。
 *
 * 渲染器只认这个接口；谁来实现在外面（笔记编辑器用 Provider 包住块树）。没有编辑层就没有
 * 可编辑的实现，BlockView 里要 editing 却拿不到层，直接抛错，不悄悄退化成只读。
 */
import { createContext, useContext, type ReactNode } from 'react'
import type { BlockAction } from '../editor/core/actions'

export interface EditableLayer {
  readonly: boolean
  placeholder?: string
  onContentChange: (blockId: string, content: string) => void
  onAction: (action: BlockAction) => void
}

const EditableLayerContext = createContext<EditableLayer | null>(null)

export function useEditableLayer(): EditableLayer | null {
  return useContext(EditableLayerContext)
}

export function EditableLayerProvider({ layer, children }: { layer: EditableLayer; children: ReactNode }) {
  return <EditableLayerContext.Provider value={layer}>{children}</EditableLayerContext.Provider>
}
