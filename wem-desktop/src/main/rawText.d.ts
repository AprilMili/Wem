/** 构建期把文本文件内联成字符串（主进程读 tokens.css 定首屏底色） */
declare module '*?raw' {
  const text: string
  export default text
}