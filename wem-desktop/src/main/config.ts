/**
 * 桌面端本地配置：界面布局（窗口尺寸随窗口一起管，同一份文件）
 *
 * 放 Electron 的 userData（应用自己的配置位），不进 daemon 数据根——那是 daemon
 * 的目录，界面状态不该混进去。写盘走「临时文件 + rename」：中途崩了也不会留下
 * 半截 JSON，下次读到的要么是旧值要么是新值。
 */

import { app } from 'electron'
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { ThemeSetting } from '../shared/themeDocument'

export interface DesktopConfig {
  /** 界面布局（窗口区的标签、两条活动栏与侧边栏的宽度），由界面序列化后交过来（主进程不解释它的形状） */
  layout?: unknown
  /** 主题与模式（主题是这一端的显示偏好，不进 daemon 的 settings.json） */
  theme?: ThemeSetting
}

function configFile(): string {
  return path.join(app.getPath('userData'), 'desktop-config.json')
}

/** 读配置：文件不存在、坏掉都当空配置（界面自己会退回默认布局） */
export function readConfig(): DesktopConfig {
  const file = configFile()
  if (!existsSync(file)) return {}
  try {
    const parsed: unknown = JSON.parse(readFileSync(file, 'utf8'))
    return typeof parsed === 'object' && parsed !== null ? (parsed as DesktopConfig) : {}
  } catch (error) {
    console.warn(`[config] 读不出来，按空配置处理：${file}`, error)
    return {}
  }
}

export function writeConfig(config: DesktopConfig): void {
  const file = configFile()
  mkdirSync(path.dirname(file), { recursive: true })
  const temporary = `${file}.tmp`
  writeFileSync(temporary, JSON.stringify(config, null, 2), 'utf8')
  renameSync(temporary, file)
}