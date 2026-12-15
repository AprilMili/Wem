/**
 * highlight.js 11 不带类型声明，DefinitelyTyped 上的 @types/highlight.js 还是 9 的接口（位置参数），
 * 和现在的运行时对不上。这里只声明用到的两面，多用了再补。
 */
declare module 'highlight.js/lib/common' {
  const hljs: {
    /** 认不认识这门语言；不认识返回 undefined */
    getLanguage(name: string): unknown
    highlight(code: string, options: { language: string; ignoreIllegals: boolean }): { value: string }
  }
  export default hljs
}
