/**
 * 输入历史：对话输入框里 ↑ 翻的那几句（一份 localStorage，两个对话面板共用）
 *
 * 存的是自由格式的旧数据：读回来先校验形状（数组、每项都是字符串），混进去的别的东西扔掉；
 * 写回去失败（配额满、存储被禁）只留一句痕，不能让发送跟着失败——历史是附带品。
 */

export const INPUT_HISTORY_KEY = 'wem-input-history'
/** 留最近多少条：够翻几十句，又不至于让存储里躺一份大字符串 */
export const INPUT_HISTORY_LIMIT = 50

/** 存储里的原文 → 历史列表；认不出就是空的，非字符串的项丢掉 */
export function parseInputHistory(raw: string | null): string[] {
  if (raw === null) return []
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return []
  }
  if (!Array.isArray(parsed)) return []
  return parsed.filter((item): item is string => typeof item === 'string').slice(-INPUT_HISTORY_LIMIT)
}

/** 追加一句：同一句挪到最末，超过上限丢最旧的；返回新数组，不改传入的 */
export function pushInputHistory(history: readonly string[], text: string): string[] {
  const next = [...history.filter((item) => item !== text), text]
  return next.length > INPUT_HISTORY_LIMIT ? next.slice(next.length - INPUT_HISTORY_LIMIT) : next
}

/** 从存储读：没有存储或数据坏了都是空历史 */
export function loadInputHistory(storage: Pick<Storage, 'getItem'> | null): string[] {
  if (storage === null) return []
  try {
    return parseInputHistory(storage.getItem(INPUT_HISTORY_KEY))
  } catch {
    return []
  }
}

/** 写回存储；写不进去只留痕，不让发送失败 */
export function saveInputHistory(storage: Pick<Storage, 'setItem'> | null, history: readonly string[]): void {
  if (storage === null) return
  try {
    storage.setItem(INPUT_HISTORY_KEY, JSON.stringify(history))
  } catch (error) {
    console.warn('[chat] 输入历史写不进去：', error)
  }
}
