/**
 * ==高亮== 的 mdast 一侧：micromark 切出来的 mark 进树，写回行内 Markdown 还是 ==文本==。
 *
 * 语法本身用现成的 micromark-extension-mark。这两个小钩子没装 mdast-util-mark：它拖着整棵
 * micromark@3 的旧依赖，而写法就这么几行（和它的一样）。和编辑器的 ==文本== 是同一个意思，
 * 渲染时走同一个 mark 节点、同一个 <mark>。
 */
import type { Extension, Handle } from 'mdast-util-from-markdown'
import type { Handle as ToMarkdownHandle, Options } from 'mdast-util-to-markdown'

// 把 mark 加进 mdast 的类型：行内节点，写回时它是一种 construct。
// 继承 Node 而不是 Parent：Parent 的子块是 Node[]，再写成 PhrasingContent[] 会绕回 Mark 自己，判不了继承
declare module 'mdast' {
  interface Mark extends Node {
    type: 'mark'
    children: PhrasingContent[]
  }
  interface PhrasingContentMap {
    mark: Mark
  }
  // 进 Nodes 的联合（它只看 RootContentMap），进树的钩子和写回的 handlers 才认这个键
  interface RootContentMap {
    mark: Mark
  }
}

declare module 'mdast-util-to-markdown' {
  interface ConstructNameMap {
    mark: 'mark'
  }
}

const enterMark: Handle = function (token) {
  this.enter({ type: 'mark', children: [] }, token)
}

const exitMark: Handle = function (token) {
  this.exit(token)
}

export const markFromMarkdown: Extension = {
  canContainEols: ['mark'],
  enter: { mark: enterMark },
  exit: { mark: exitMark },
}

const writeMark: ToMarkdownHandle = function (node, _parent, state, info) {
  const tracker = state.createTracker(info)
  const exit = state.enter('mark')
  let value = tracker.move('==')
  value += state.containerPhrasing(node, { ...tracker.current(), before: value, after: '=' })
  value += tracker.move('==')
  exit()
  return value
}

/** 正文里的 = 在行内要转义，免得写回去时凑出一对高亮 */
export const markToMarkdown: Options = {
  unsafe: [{ character: '=', inConstruct: 'phrasing' }],
  handlers: { mark: writeMark },
}
