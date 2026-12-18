/**
 * 知识库的类型。
 *
 * 全部来自协议生成的那一份，这里只转出，不另写。块在文件里、接口上和这里是同一个
 * 形状：id、type、content、ref、props、children。
 */
import type { BlockNodeView } from '@/api/generated/BlockNodeView'

export type { BlockChange } from '@/api/generated/BlockChange'
export type { BlockNodeView }
export type { DocTreeView } from '@/api/generated/DocTreeView'
export type { DocumentSnapshot } from '@/api/generated/DocumentSnapshot'
export type { DocumentSummary } from '@/api/generated/DocumentSummary'
export type { Position } from '@/api/generated/Position'
export type { SearchHitView } from '@/api/generated/SearchHitView'
export type { WorkspaceInfoView } from '@/api/generated/WorkspaceInfoView'

/** 块的类型名，和协议里 BlockType 的变体一致，snake_case。 */
export type BlockType = BlockNodeView['type']
