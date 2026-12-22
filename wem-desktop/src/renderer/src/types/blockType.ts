import type { BlockNodeView } from '@/api/generated/BlockNodeView'

/** 块的类型名，和协议里 BlockType 的变体一致，snake_case。 */
export type BlockType = BlockNodeView['type']