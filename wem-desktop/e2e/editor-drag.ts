/**
 * 拖拽：node e2e/editor-drag.ts
 *
 * 用块手柄把块拖到别的位置。HTML5 拖放在 puppeteer 里走 CDP 的拖拽拦截：开了
 * Input.setInterceptDrags 之后，鼠标按下、移动会真的触发 dragstart，拖拽数据被浏览器截下来交给测试，
 * 测试再用 Input.dispatchDragEvent 在落点派发 dragenter / dragover / drop（puppeteer 的
 * setDragInterception + mouse.drag/drop 就是这么做的）。和手拖是同一条浏览器路径，只是数据由测试转交。
 *
 * 六次拖放，每次都量松手 → drop 处理完、→ 后端落盘，并用 documents.get 核对整棵树：
 * 1. 段落 p1 拖到段落 p4 的下半区 → 排到 p4 后面；
 * 2. 带子列表的列表项 i2 拖到同列表 i4 的下半区 → 连子树一起挪到 i4 后面；
 * 3. 段落 p2 拖到列表项 i1 上 → 段落装不进列表：指示器不亮，松手树不动，编辑器提示一声；
 * 4. 段落 p4 拖到标题 h1 的上半区 → 排到标题前面；
 * 5. 列表项 i4 拖到代码块 c1 的上半区 → 列表项不能离开列表：同 3；
 * 6. 整个列表 l1 用它自己的拖柄拖到标题 h1 前面 → 连着项一起挪（列表块自己的拖柄排在正文右边）。
 */
import assert from 'node:assert/strict'
import { setTimeout as sleep } from 'node:timers/promises'
import { withWem } from './harness.ts'
import { dismissNotice, dragBlock, handleCenterOf, waitPersisted, type DragOutcome } from './dragBlock.ts'
import {
  adoptPersonalSpace,
  appendBlocks,
  countBlocks,
  createDocument,
  editorNotice,
  openDocInUi,
  readDomTree,
  sameSignature,
  signature,
  waitSaved,
  type Block,
  type DomBlock,
  type Snapshot,
} from './editor.ts'

const TITLE = '拖拽场景'
const REFUSED_NOTICE = '这里放不下这一块。'

const BLOCKS: Block[] = [
  { id: 'h1', type: 'heading', content: '一、标题', props: { level: 2 } },
  { id: 'p1', type: 'paragraph', content: '甲：第一段' },
  { id: 'p2', type: 'paragraph', content: '乙：第二段' },
  { id: 'p3', type: 'paragraph', content: '丙：第三段' },
  { id: 'p4', type: 'paragraph', content: '丁：第四段' },
  {
    id: 'l1',
    type: 'list',
    props: { ordered: false },
    children: [
      { id: 'i1', type: 'list_item', content: '项一' },
      {
        id: 'i2',
        type: 'list_item',
        content: '项二',
        children: [
          {
            id: 'l2',
            type: 'list',
            props: { ordered: false },
            children: [{ id: 'i3', type: 'list_item', content: '子项' }],
          },
        ],
      },
      { id: 'i4', type: 'list_item', content: '项三' },
    ],
  },
  { id: 'c1', type: 'code_block', content: 'const a = 1\nconsole.log(a)', props: { language: 'javascript' } },
]

const t0 = performance.now()

await withWem(async (w) => {
  const page = w.page
  // 拖柄在正文左边 46 px 内，视口太窄会被滚动容器裁掉；宽一点
  await page.setViewport({ width: 1600, height: 1000 })
  const { workspace, docId } = await createDocument(w, TITLE)
  await appendBlocks(w, workspace, docId, BLOCKS)
  await adoptPersonalSpace(w)
  await openDocInUi(page, TITLE, countBlocks(BLOCKS))
  await page.setDragInterception(true)

  const initial = signature(await readDomTree(page))
  assert.deepEqual(topIds(await readDomTree(page)), ['h1', 'p1', 'p2', 'p3', 'p4', 'l1', 'c1'], '打开时的顶层顺序')

  // ─── 列表块自己的拖柄和切换按钮 ───
  // 拖柄平时透明、不接事件：指针进了列表才亮起来。先把指针移过去再量
  const listHandle = await handleCenterOf(page, 'l1')
  await page.mouse.move(listHandle.x, listHandle.y)
  await sleep(250)
  const own = await page.evaluate(listOwnControls)
  assert.ok(own.handle.visible && own.toggle.visible, `列表块自己的拖柄和切换按钮该可见：${JSON.stringify(own)}`)
  assert.match(own.hit, /wem-drag-handle/, `点拖柄位置该命中拖柄，实际命中 ${own.hit}`)
  console.log(`列表块自己的控件：拖柄 ${describeRect(own.handle)}，切换有序/无序按钮 ${describeRect(own.toggle)}，点拖柄位置命中的是它自己 ✓`)

  // ─── 切换有序/无序：点得到，属性落盘，再点回来 ───
  const orderedNow = (snapshot: Snapshot): boolean =>
    snapshot.document.children.find((block) => block.type === 'list')?.props?.ordered === true
  const toggleStarted = Date.now()
  await page.evaluate(() => {
    document.querySelector<HTMLButtonElement>('[data-block-id="l1"] > .wem-block-content .wem-list-toggle-btn')?.click()
  })
  await waitSaved(w, workspace, docId, orderedNow, '列表切成有序')
  const switchedMs = Date.now() - toggleStarted
  await page.evaluate(() => {
    document.querySelector<HTMLButtonElement>('[data-block-id="l1"] > .wem-block-content .wem-list-toggle-btn')?.click()
  })
  await waitSaved(w, workspace, docId, (snapshot) => !orderedNow(snapshot), '列表切回无序')
  console.log(`切换有序/无序按钮：点一下 ${switchedMs} ms 后属性 ordered=true 落盘，再点回来也落盘 ✓`)

  // ─── 折叠：折起来子项收进去，展开回来 ───
  const folded = await page.evaluate(toggleListCollapse)
  assert.ok(folded.after < 2, `折叠后子项区该收成 0 高：${JSON.stringify(folded)}`)
  assert.equal(folded.titleAfter, '展开子块')
  const unfolded = await page.evaluate(toggleListCollapse)
  assert.equal(unfolded.titleAfter, '折叠子块')
  assert.ok(Math.abs(unfolded.after - folded.before) < 2, `展开回来高度该复原：${JSON.stringify(unfolded)}`)
  console.log(`列表折叠按钮：子项区 ${folded.before.toFixed(0)} px → 折起来 ${folded.after.toFixed(1)} px → 展开 ${unfolded.after.toFixed(0)} px ✓`)

  // ─── 1. 段落拖到另一段后面 ───
  const first = await dragBlock(w, 'p1', 'p4', 'lower')
  assert.deepEqual(topIds(await readDomTree(page)), ['h1', 'p2', 'p3', 'p4', 'p1', 'l1', 'c1'], 'p1 应排到 p4 后面')
  console.log(`拖放 1  段落 p1 → p4 后面：松手 → drop 处理完 ${first.domMs} ms，指示器 ${describeIndicator(first)}，→ 落盘并核对 ${await waitPersisted(w, workspace, docId, page)} ms`)

  // ─── 2. 带子树的列表项拖到同层另一项后面 ───
  const second = await dragBlock(w, 'i2', 'i4', 'lower')
  const afterSecond = await readDomTree(page)
  assert.deepEqual(listItemIds(afterSecond, 'l1'), ['i1', 'i4', 'i2'], 'i2 应连子树挪到 i4 后面')
  assert.deepEqual(listItemIds(afterSecond, 'l2'), ['i3'], 'i2 下面的子列表要跟着走')
  console.log(`拖放 2  列表项 i2（带子列表）→ i4 后面：松手 → drop 处理完 ${second.domMs} ms，指示器 ${describeIndicator(second)}，→ 落盘并核对 ${await waitPersisted(w, workspace, docId, page)} ms`)

  // ─── 3. 拖到装不下的地方：段落进不了列表 ───
  const beforeThird = signature(await readDomTree(page))
  const third = await dragBlock(w, 'p2', 'i1', 'upper')
  assert.ok(sameSignature(signature(await readDomTree(page)), beforeThird), '段落装不进列表，树不该动')
  assert.equal(third.indicators, 0, '装不下的位置不该亮指示器')
  assert.ok((await editorNotice(page))?.startsWith(REFUSED_NOTICE) === true, '松手该有一句「这里放不下」的提示')
  await dismissNotice(page)
  console.log(`拖放 3  段落 p2 → 列表项 i1 上（装不下）：指示器 ${describeIndicator(third)}，树没动 ✓，提示「${REFUSED_NOTICE}」，后端核对一致 ${await waitPersisted(w, workspace, docId, page)} ms`)
  console.log(`截图    ${await w.shot('drag-refused')}`)

  // ─── 4. 段落拖到标题前面 ───
  const fourth = await dragBlock(w, 'p4', 'h1', 'upper')
  assert.deepEqual(topIds(await readDomTree(page)), ['p4', 'h1', 'p2', 'p3', 'p1', 'l1', 'c1'], 'p4 应排到 h1 前面')
  console.log(`拖放 4  段落 p4 → 标题 h1 前面：松手 → drop 处理完 ${fourth.domMs} ms，指示器 ${describeIndicator(fourth)}，→ 落盘并核对 ${await waitPersisted(w, workspace, docId, page)} ms`)

  // ─── 5. 列表项拖出列表 ───
  const beforeFifth = signature(await readDomTree(page))
  const fifth = await dragBlock(w, 'i4', 'c1', 'upper')
  assert.ok(sameSignature(signature(await readDomTree(page)), beforeFifth), '列表项不能离开列表，树不该动')
  assert.equal(fifth.indicators, 0, '列表外的位置不该给列表项亮指示器')
  assert.ok((await editorNotice(page))?.startsWith(REFUSED_NOTICE) === true, '松手该有一句「这里放不下」的提示')
  await dismissNotice(page)
  console.log(`拖放 5  列表项 i4 → 代码块 c1 前面（拖出列表）：指示器 ${describeIndicator(fifth)}，树没动 ✓，根下没出现孤立的列表项，提示「${REFUSED_NOTICE}」`)

  // ─── 6. 整个列表拖到标题前面 ───
  const sixth = await dragBlock(w, 'l1', 'h1', 'upper')
  const afterSixth = await readDomTree(page)
  assert.deepEqual(topIds(afterSixth), ['p4', 'l1', 'h1', 'p2', 'p3', 'p1', 'c1'], '整个列表应排到 h1 前面')
  assert.deepEqual(listItemIds(afterSixth, 'l1'), ['i1', 'i4', 'i2'], '列表里的项原样跟着')
  assert.deepEqual(listItemIds(afterSixth, 'l2'), ['i3'], '嵌套的子列表也跟着')
  console.log(`拖放 6  列表 l1（整个列表）→ 标题 h1 前面：松手 → drop 处理完 ${sixth.domMs} ms，指示器 ${describeIndicator(sixth)}，→ 落盘并核对 ${await waitPersisted(w, workspace, docId, page)} ms`)
  console.log(`截图    ${await w.shot('drag-final')}`)

  // 只有第 3、5 次没改结构，块数始终不变
  assert.equal(initial.length, signature(await readDomTree(page)).length, '拖放不改块数')
})

console.log(`\n拖拽场景通过，总用时 ${Math.round(performance.now() - t0)} ms`)

function describeIndicator(outcome: DragOutcome): string {
  return outcome.indicators === 0 ? '没亮' : `亮了 ${outcome.indicators} 条`
}

function describeRect(rect: { width: number; height: number; visible: boolean }): string {
  return `${rect.width.toFixed(0)}×${rect.height.toFixed(0)} px，${rect.visible ? '可见' : '不可见'}`
}

function topIds(blocks: DomBlock[]): string[] {
  return blocks.map((block) => block.id)
}

function listItemIds(blocks: DomBlock[], listId: string): string[] {
  const find = (nodes: DomBlock[]): DomBlock | undefined => {
    for (const node of nodes) {
      if (node.id === listId) return node
      const nested = find(node.children)
      if (nested !== undefined) return nested
    }
    return undefined
  }
  return find(blocks)?.children.map((child) => child.id) ?? []
}

interface OwnControls {
  handle: { width: number; height: number; visible: boolean }
  toggle: { width: number; height: number; visible: boolean }
  /** 拖柄中心那个点上实际命中的元素 */
  hit: string
}

interface CollapseOutcome {
  titleBefore: string
  titleAfter: string
  /** 子项容器的高度：按之前、过渡走完之后 */
  before: number
  after: number
}

/** 按一下列表块自己的折叠按钮，量子项容器的高度变化（等 0.25s 的过渡走完） */
async function toggleListCollapse(): Promise<CollapseOutcome> {
  const scope = '[data-block-id="l1"] > .wem-block-content'
  const button = [...document.querySelectorAll<HTMLButtonElement>(`${scope} .wem-block-gutter button`)].find(
    (b) => b.title === '折叠子块' || b.title === '展开子块',
  )
  if (button === undefined) throw new Error('列表块上没有折叠按钮')
  const wrapper = document.querySelector<HTMLElement>('[data-block-id="l1"] > .wem-block-children-wrapper')
  if (wrapper === null) throw new Error('列表块下面没有子项容器')
  const titleBefore = button.title
  const before = wrapper.getBoundingClientRect().height
  button.click()
  await new Promise((resolve) => setTimeout(resolve, 400))
  return { titleBefore, titleAfter: button.title, before, after: wrapper.getBoundingClientRect().height }
}

/** 列表块自己的拖柄和切换按钮长什么样、点不点得到 */
function listOwnControls(): OwnControls {
  const measure = (selector: string) => {
    const el = document.querySelector<HTMLElement>(selector)
    if (el === null) return { width: 0, height: 0, visible: false }
    const rect = el.getBoundingClientRect()
    const style = getComputedStyle(el)
    return { width: rect.width, height: rect.height, visible: rect.width > 0 && rect.height > 0 && style.visibility !== 'hidden' }
  }
  const scope = '[data-block-id="l1"] > .wem-block-content'
  const handle = measure(`${scope} .wem-drag-handle`)
  const toggle = measure(`${scope} .wem-list-toggle-btn`)
  const handleEl = document.querySelector<HTMLElement>(`${scope} .wem-drag-handle`)
  const rect = handleEl?.getBoundingClientRect()
  // 调用前指针已经停在这行的拖柄上（列表进入 hover，gutter 亮起来接事件），命中测试才是真话
  const hitEl = rect === undefined ? null : document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
  const hit =
    hitEl === null
      ? '(没有这个元素或什么都没命中)'
      : hitEl.closest('.wem-drag-handle') !== null
        ? `wem-drag-handle（里面的 ${hitEl.tagName.toLowerCase()}）`
        : (hitEl.getAttribute('class') ?? hitEl.tagName)
  return { handle, toggle, hit }
}
