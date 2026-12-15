/**
 * ==高亮== 的语法扩展（micromark-extension-mark，mdast 生态里现成的那个）不带类型声明，这里声明用到的一面。
 * mdast 一侧的钩子和 mark 节点的类型在 components/block/markExtension.ts。
 */
declare module 'micromark-extension-mark' {
  import type { Extension } from 'micromark-util-types'
  export function pandocMark(): Extension
}
