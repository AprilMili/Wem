/**
 * Plugins — 插件系统入口
 *
 * 导出 PluginHost 的公开 API 和挂载点组件。入口 manifest 的来源（原先经 preload
 * 的 plugins:getAll 从主进程扫描）随白名单收窄一起摘掉了，等 M3 的插件宿主接回
 * 来（见 plugins/bridge.ts）。页面挂载点 PluginPage 由 EditorArea 渲染。
 */

export {
  setManifests, ensurePluginLoaded, unloadPlugin, openPluginPage, pluginPageTabId,
  isPluginLoaded, getLoadedPlugins, emitPluginEvent,
} from './host'
export { PluginPanel } from './PluginPanel'
export { PluginPage } from './PluginPage'
export type {
  PluginManifest, PluginContext, PanelConfig, PageConfig, CommandConfig, Disposable,
  PluginRpc, PluginStorage, PluginFs, PluginEvent, LoadedPlugin, ManifestPage, ManifestPanel, ManifestSetting,
} from './types'
