/**
 * 知识库在界面上的共用叫法：归属标签（全局，或者它所在的那个工作台文件夹的名字）。
 */

import { fileBaseName } from '@/lib/paths'
import type { KnowledgeBase } from '@/stores/knowledgeBases'

/** 归属：全局，或者它所在的那个文件夹的名字 */
export function scopeLabel(base: KnowledgeBase): string {
  return base.scope.kind === 'global' ? '全局' : fileBaseName(base.scope.folder)
}
