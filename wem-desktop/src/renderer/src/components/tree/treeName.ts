/**
 * 树里文件名的截断拆分：词干与扩展名分开，词干 truncate、扩展名 shrink-0，
 * 这样长文件名截断后扩展名还在（report.md 不会截成 repo…）。
 * 点开头的隐藏文件（.gitignore）没有扩展名，整段都是词干。
 */

export interface DisplayNameParts {
  stem: string
  extension: string
}

export function splitDisplayName(name: string): DisplayNameParts {
  const dot = name.lastIndexOf('.')
  if (dot <= 0 || dot === name.length - 1) return { stem: name, extension: '' }
  return { stem: name.slice(0, dot), extension: name.slice(dot) }
}