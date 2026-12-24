/**
 * 行内 Markdown → HTML（node --test 跑，不碰 DOM）。编辑器的 contentEditable 和只读块树都从这里拿 HTML，
 * 这里钉住的是解析器现在的样子：认哪些标记、嵌套怎么套、不配对的怎么留。
 * 和 CommonMark 不一样的地方单独成条：改成规范之前，它们就是现状。
 */
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { escapeHtml, inlineMarkdownToHtml, isSafeHref, renderInlineHtml } from './inlineMarkdown.ts'

test('粗体、斜体、代码、高亮、下划线、删除线各变成自己的标签', () => {
  assert.equal(inlineMarkdownToHtml('**粗**、*斜*、`码`'), '<strong>粗</strong>、<em>斜</em>、<code>码</code>')
  assert.equal(inlineMarkdownToHtml('==亮== ++下++ ~~删~~'), '<mark>亮</mark> <u>下</u> <del>删</del>')
})

test('行内公式变成 span，LaTeX 原样放在里面，挂上 DOM 之后才由 KaTeX 画', () => {
  assert.equal(
    inlineMarkdownToHtml('看 $x^2$ 这个'),
    '看 <span class="inline-math" data-type="inline-math">x^2</span> 这个',
  )
})

test('链接在编辑器里是带属性的 span，只读的地方才是 a；链接文字里的行内格式照样解析', () => {
  assert.equal(
    inlineMarkdownToHtml('[**粗**](https://a.b/c)'),
    '<span data-type="link" data-href="https://a.b/c"><strong>粗</strong></span>',
  )
  assert.equal(
    renderInlineHtml([{ type: 'link', href: 'https://a.b/c', children: [{ type: 'text', text: '链' }] }], 'anchor'),
    '<a href="https://a.b/c">链</a>',
  )
})

test('格式可以套格式：粗体里的斜体先是斜体，再一起包进 strong', () => {
  assert.equal(inlineMarkdownToHtml('**粗 *斜* 粗**'), '<strong>粗 <em>斜</em> 粗</strong>')
  assert.equal(inlineMarkdownToHtml('==**粗**亮=='), '<mark><strong>粗</strong>亮</mark>')
})

test('代码和公式是字面量：里面的标记不解析，照原样放着', () => {
  assert.equal(inlineMarkdownToHtml('`**不粗** $不公式$`'), '<code>**不粗** $不公式$</code>')
  assert.equal(inlineMarkdownToHtml('$a **不粗**$'), '<span class="inline-math" data-type="inline-math">a **不粗**</span>')
})

test('文字里的 <、>、& 转义成实体，代码和公式里的也转义', () => {
  assert.equal(inlineMarkdownToHtml('a < b & c > d'), 'a &lt; b &amp; c &gt; d')
  assert.equal(inlineMarkdownToHtml('`<&>`'), '<code>&lt;&amp;&gt;</code>')
  assert.equal(escapeHtml('<a>&'), '&lt;a&gt;&amp;')
})

test('引号也转义：链接地址拼进属性的引号里，切不断属性就塞不进别的东西；图片的地址和替代文字同一把尺子', () => {
  assert.equal(
    inlineMarkdownToHtml('[x](https://a.b/" onmouseover="alert(1))'),
    '<span data-type="link" data-href="https://a.b/&quot; onmouseover=&quot;alert(1">x</span>)',
  )
  assert.equal(escapeHtml('"双" \'单\''), '&quot;双&quot; &#39;单&#39;')
  assert.equal(
    renderInlineHtml([{ type: 'image', src: 'https://a.b/x.png" onerror="alert(1)', alt: 'a"b' }], 'anchor'),
    '<img src="https://a.b/x.png&quot; onerror=&quot;alert(1)" alt="a&quot;b">',
  )
})

test('正文里的换行是软换行：画成 br，一行一个', () => {
  assert.equal(inlineMarkdownToHtml('行一\n行二'), '行一<br>行二')
  assert.equal(inlineMarkdownToHtml('a\n\nb'), 'a<br><br>b')
  assert.equal(inlineMarkdownToHtml('行一\n行二').includes('\n'), false, '换行符本身不留在 HTML 里')
})

test('不配对的标记当普通文字留着', () => {
  for (const src of ['*没合', '**没合', '$没合', '`没合', '==没合', '++没合', '~~没合', '****']) {
    assert.equal(inlineMarkdownToHtml(src), src, src)
  }
})

test('地址只认 http、https、mailto、wem 四种开头；别的不做成链接，整段原样留着', () => {
  for (const href of ['https://a.b', 'http://a.b', 'mailto:a@b.c', 'wem://doc/x']) assert.ok(isSafeHref(href), href)
  for (const href of ['javascript:alert(1)', 'data:text/html,x', '/relative', 'ftp://a.b', '', 'HTTPS://a.b', ' https://a.b']) {
    assert.equal(isSafeHref(href), false, href)
  }
  assert.equal(inlineMarkdownToHtml('[坏](javascript:alert(1))'), '[坏](javascript:alert(1))')
  assert.equal(inlineMarkdownToHtml('[空]()'), '[空]()')
})

test('星号两侧有没有空格不算数：a * b * c 中间那段照样斜，斜的是两个星号之间的原文（和 CommonMark 不同）', () => {
  assert.equal(inlineMarkdownToHtml('a * b * c'), 'a <em> b </em> c')
})

test('三个星号包不住粗斜体：前两个配后面的倒数两个，剩下的当文字（和 CommonMark 不同）', () => {
  assert.equal(inlineMarkdownToHtml('***粗斜***'), '<strong>*粗斜</strong>*')
})

test('两个美元符号之间的都当公式，不管是不是价格', () => {
  assert.equal(
    inlineMarkdownToHtml('价格 $5 和 $10'),
    '价格 <span class="inline-math" data-type="inline-math">5 和 </span>10',
  )
})

test('反斜杠不是转义：\\*斜\\* 照样斜，反斜杠留在文字里', () => {
  assert.equal(inlineMarkdownToHtml('\\*斜\\*'), '\\<em>斜\\</em>')
})

test('链接地址到第一个右括号为止：括号里的括号不配对', () => {
  assert.equal(
    inlineMarkdownToHtml('[链](https://a.b/x(1))'),
    '<span data-type="link" data-href="https://a.b/x(1">链</span>)',
  )
})

test('空正文给空 HTML；图片和换行节点只能由别处构造，这里只负责画', () => {
  assert.equal(inlineMarkdownToHtml(''), '')
  assert.equal(
    renderInlineHtml([
      { type: 'image', src: 'https://a.b/c.png', alt: '图' },
      { type: 'break' },
      { type: 'text', text: 'a<b' },
    ]),
    '<img src="https://a.b/c.png" alt="图"><br>a&lt;b',
  )
})