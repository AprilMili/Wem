/**
 * 贴底跟随意图 —— 纯函数，不碰 DOM
 *
 * 只有用户的滚动能改变「要不要跟随底部」。程序化滚动（跟随中我们写 scrollTop）
 * 与布局变化（新内容、字体回流）都不改意图：否则用户上滚读旧内容时，被自己
 * 触发的贴底事件一冲，状态就翻回「跟随」，接下来每个 token 都把人拽回底部。
 *
 * 判定与组件分离，才好在没有 DOM 的测试里验。
 */

/**
 * 离底多远之内仍算「在底部」。滚轮一格约 100px，48px 不到半格——用户看不出
 * 这点距离的差别，收进来就不会每来一个 token 就弹出一次「回到底部」。
 */
export const FOLLOW_THRESHOLD_PX = 48

/** 判断贴底只要这三个数（结构化类型，不依赖 HTMLElement） */
export interface ScrollGeometry {
  scrollTop: number
  scrollHeight: number
  clientHeight: number
}

/** 从滚动容器取几何；组件侧唯一的 DOM 接触点 */
export function scrollGeometry(element: ScrollGeometry): ScrollGeometry {
  return {
    scrollTop: element.scrollTop,
    scrollHeight: element.scrollHeight,
    clientHeight: element.clientHeight,
  }
}

/** 离底距离（内容比视口还短时按 0：那时确实在底部） */
export function distanceFromBottom(geometry: ScrollGeometry): number {
  return Math.max(0, geometry.scrollHeight - geometry.scrollTop - geometry.clientHeight)
}

/** 一次滚动/布局信号 */
export type FollowSignal =
  | { kind: 'user-scroll'; geometry: ScrollGeometry }
  | { kind: 'programmatic-scroll' }
  | { kind: 'layout' }

/** 信号之后要不要继续跟随：只有 user-scroll 能改，其余原样 */
export function nextFollowing(following: boolean, signal: FollowSignal): boolean {
  if (signal.kind !== 'user-scroll') return following
  return distanceFromBottom(signal.geometry) < FOLLOW_THRESHOLD_PX
}

/** 跟随中才贴底：返回要写的 scrollTop；不跟随返回 null（什么都不做） */
export function stickScrollTop(following: boolean, geometry: ScrollGeometry): number | null {
  if (!following) return null
  return Math.max(0, geometry.scrollHeight - geometry.clientHeight)
}

/**
 * 这次 scroll 事件是不是我们自己写 scrollTop 引起的。浏览器按整数像素取整，
 * 留 1px 容差。
 */
export function isOwnWrite(scrollTop: number, writtenTop: number | null): boolean {
  return writtenTop !== null && Math.abs(scrollTop - writtenTop) <= 1
}