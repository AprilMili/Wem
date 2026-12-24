/**
 * SettingsPanelHeader — 设置各面板的标题行：左边面板标题，右边本面板的动作（保存 / 恢复默认）
 *
 * 标题固定在面板顶部不随表单滚动；主操作放最右，次要动作用 ghost 排在它左边。
 */

import type { ReactNode } from 'react'

export function SettingsPanelHeader({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="flex min-h-7 shrink-0 items-center justify-between gap-4">
      <h2 className="truncate text-lg font-medium text-foreground">{title}</h2>
      {children !== undefined && <div className="flex shrink-0 items-center gap-3">{children}</div>}
    </div>
  )
}