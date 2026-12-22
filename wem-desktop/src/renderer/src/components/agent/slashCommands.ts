/**
 * 斜杠命令表：两个对话面板共有的那几条，各自再补自己的
 *
 * /model 由 ChatView 自己处理（打开输入栏里的模型浮层）；其余共有的分发在
 * stores/chat 的 controls.runCommand。/new 只有文件夹对话有（助手是一条常驻长会话）。
 */

export interface ChatCommand {
  name: string
  desc: string
}

export const COMMON_COMMANDS: ChatCommand[] = [
  { name: '/model', desc: '切换模型 / 思考' },
  { name: '/compact', desc: '压缩上下文' },
  { name: '/permissions', desc: '查看权限规则' },
  { name: '/clear', desc: '清空当前对话' },
]