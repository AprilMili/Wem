/**
 * 复制一段文本到系统剪贴板；失败静默——菜单项不能因为没权限就抛到控制台外。
 */

export function copyText(text: string): void {
  void navigator.clipboard.writeText(text).catch(() => {})
}