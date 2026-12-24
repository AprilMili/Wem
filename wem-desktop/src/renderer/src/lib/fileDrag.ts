/**
 * 从文件树拖一个文件到文档树时 dataTransfer 里带的类型名：拖的和接的两端从这一处取，不各写一份字符串字面量。
 * 值是文件的绝对路径。
 */

export const FILE_DRAG_TYPE = 'application/x-wem-file'
/** 文档树里拖一篇文档到文件夹上（换文件夹）：值是文档 id */
export const DOC_DRAG_TYPE = 'application/x-wem-doc'