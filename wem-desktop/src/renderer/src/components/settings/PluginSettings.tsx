/**
 * PluginSettings — 插件设置面板
 *
 * 读各插件 manifest.settings 声明渲染统一表单（string/password/number/
 * boolean/select）。声明式的好处：插件零 UI 成本拿到配置界面，密钥类配置有
 * 统一入口。
 *
 * 值的持久化暂缺：它原本走 preload 的 plugins:storage，白名单收窄后要等 M3 的
 * 插件宿主。没有插件 manifest 时这一页本来也是空的。
 */

import { useEffect, useState } from 'react'
import { usePluginStore } from '@/stores/pluginStore'
import type { ManifestSetting } from '@/plugins/types'
import { Switch } from '@/components/ui/switch'
import { Label } from '@/components/ui/label'

/** 单个插件的设置组：标题 + 表单项 */
function PluginSettingGroup({ title, settings }: {
  title: string
  settings: ManifestSetting[]
}) {
  return (
    <div>
      <h3 className="text-sm font-medium text-foreground/80 mb-3">{title}</h3>
      <div className="space-y-3">
        {settings.map((s) => (
          <SettingField key={s.key} setting={s} />
        ))}
      </div>
    </div>
  )
}

/** 单个设置项：按 type 渲染控件 */
function SettingField({ setting }: { setting: ManifestSetting }) {
  const [value, setValue] = useState<string>(String(setting.default ?? ''))

  // 在持久化接上之前这里只有 manifest 的默认值：改了不落盘，下次打开又是默认值
  useEffect(() => {
    setValue(String(setting.default ?? ''))
  }, [setting.default])

  const save = (v: string) => {
    setValue(v)
  }

  return (
    <div className="flex items-center justify-between gap-4 py-1">
      <div className="min-w-0">
        <Label className="text-sm font-normal">{setting.label}</Label>
      </div>
      <div className="shrink-0 w-56">
        {setting.type === 'boolean' ? (
          <Switch
            checked={value === 'true'}
            onCheckedChange={(v) => save(String(v))}
          />
        ) : setting.type === 'select' ? (
          <select
            value={value}
            onChange={(e) => save(e.target.value)}
            className="w-full h-8 rounded-md border border-border bg-background px-2 text-sm text-foreground outline-none"
          >
            {(setting.options ?? []).map((o) => (
              <option key={o.value} value={o.value}>{o.label}</option>
            ))}
          </select>
        ) : (
          <input
            type={setting.type === 'password' ? 'password' : setting.type === 'number' ? 'number' : 'text'}
            value={value}
            placeholder={setting.placeholder}
            onChange={(e) => save(e.target.value)}
            className="w-full h-8 rounded-md border border-border bg-background px-2 text-sm text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
          />
        )}
      </div>
    </div>
  )
}

export function PluginSettings() {
  const manifests = usePluginStore((s) => s.manifests)
  const withSettings = manifests.filter((m) => (m.settings?.length ?? 0) > 0)

  if (withSettings.length === 0) {
    return (
      <p className="text-sm text-muted-foreground">
        没有声明设置项的插件。安装插件后，其配置会出现在这里。
      </p>
    )
  }

  return (
    <div className="space-y-6">
      {withSettings.map((m) => (
        <PluginSettingGroup
          key={m.name}
          title={m.title}
          settings={m.settings!}
        />
      ))}
    </div>
  )
}
