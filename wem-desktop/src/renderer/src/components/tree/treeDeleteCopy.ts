/**
 * 删除前的确认文案：一份文案两棵树共用，测试直接断言这里。
 *
 * 文件与文档删进系统回收站；知识库的空文件夹走 folders.delete，只删空目录、不进回收站。
 */

export interface DeleteConfirmCopy {
  title: string
  description: string
  confirmLabel: string
}

export function fileDeleteCopy(name: string, isFolder: boolean): DeleteConfirmCopy {
  return {
    title: `删除${isFolder ? '文件夹' : '文件'}「${name}」？`,
    description: isFolder
      ? '文件夹和里面的内容都会移进系统回收站，之后可以从回收站还原。'
      : '文件会移进系统回收站，之后可以从回收站还原。',
    confirmLabel: '移进回收站',
  }
}

export function documentDeleteCopy(title: string): DeleteConfirmCopy {
  return {
    title: `删除文档「${title}」？`,
    description: '这篇文档对应的文件会移进系统回收站，之后可以从回收站还原。',
    confirmLabel: '移进回收站',
  }
}

export function emptyFolderDeleteCopy(name: string): DeleteConfirmCopy {
  return {
    title: `删除文件夹「${name}」？`,
    description: '只删除空文件夹；删掉后不能找回。',
    confirmLabel: '删除文件夹',
  }
}