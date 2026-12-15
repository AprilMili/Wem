/**
 * 汉堡菜单与快捷键共用的界面动作
 *
 * 菜单项点了，主进程按名字推过来（menu.onAction）；没有应用菜单的平台快捷键没有菜单角色
 * 兜底，Ctrl+N、Ctrl+, 在这里接。两条路最后都走 runMenuAction，动作只有一份。
 */

import { useEffect } from 'react'
import type { MenuAction } from '@/api/wemBridge'
import { wemBridge } from '@/api/wemBridge'
import { pickFolderToOpen } from '@/lib/pickFolderToOpen'
import { useAgentStore } from '@/stores/agentStore'
import { CHAT_TAB } from './windowModel'
import { useWindowStore } from './windowStore'

export function runMenuAction(action: MenuAction, openSettings: () => void): void {
  switch (action) {
    case 'session.new':
      // 与侧边栏「新建对话」同一条路：开一块空白对话，把会话标签开在当前激活的窗口
      void useAgentStore.getState().newSession()
      useWindowStore.getState().openTab(CHAT_TAB)
      return
    case 'folder.open':
      void pickFolderToOpen()
      return
    case 'settings.open':
      openSettings()
  }
}

/** 快捷键表：与主进程菜单模板里写的 accelerator 是同一组键 */
const SHORTCUTS: Record<string, MenuAction> = { n: 'session.new', ',': 'settings.open' }

export function useMenuActions(openSettings: () => void): void {
  useEffect(() => {
    const bridge = wemBridge()
    const unsubscribe =
      bridge?.menu.onAction((action) => runMenuAction(action, openSettings)) ?? (() => undefined)
    const onKeyDown = (event: KeyboardEvent): void => {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.isComposing) return
      const action = SHORTCUTS[event.key.toLowerCase()]
      if (action === undefined) return
      event.preventDefault()
      runMenuAction(action, openSettings)
    }
    window.addEventListener('keydown', onKeyDown)
    return () => {
      unsubscribe()
      window.removeEventListener('keydown', onKeyDown)
    }
  }, [openSettings])
}