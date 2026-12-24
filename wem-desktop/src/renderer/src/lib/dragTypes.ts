/**
 * 拖动时 dataTransfer 里带的类型名：拖的和接的两端从这一处取，不各写一份字符串字面量。
 */

/** 从文件树拖一个文件：值是这个文件的绝对路径（拖到文档树的文件夹上收录进知识库） */
export const FILE_DRAG_TYPE = 'application/x-wem-file'