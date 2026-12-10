/**
 * 右侧标签区模型的规则（node --test 跑，纯数据不碰 DOM）
 *
 * 这些是文档里写死的约束：上限四个区、拖走最后一个标签就收起、同一标签只在一处、
 * 布局能原样存回来。点界面验不了「不许第 5 个区」，所以钉在这里。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  DOCK_TABS,
  MAX_REGIONS,
  MIN_REGION_HEIGHT,
  defaultDockLayout,
  deserializeDockLayout,
  moveTab,
  selectTab,
  serializeDockLayout,
  setDockCollapsed,
  setDockWidth,
  setRegionSize,
  splitRegion,
} from './dockModel.ts'
import type { DockLayout, DockTab } from './dockModel.ts'

function sizeSum(layout: DockLayout): number {
  return Math.round(layout.regions.reduce((sum, region) => sum + region.size, 0))
}

/** 全部出现过的标签（用来验「同一标签只在一处」） */
function allTabs(layout: DockLayout): DockTab[] {
  return layout.regions.flatMap((region) => region.tabs)
}

function assertHealthy(layout: DockLayout): void {
  assert.ok(layout.regions.length >= 1, '至少留一个区')
  assert.ok(layout.regions.length <= MAX_REGIONS, '区数不超过上限')
  assert.equal(sizeSum(layout), 100, '高度之和为 100')
  const tabs = allTabs(layout)
  assert.equal(new Set(tabs).size, tabs.length, '同一标签不能出现在两个区')
  for (const region of layout.regions) {
    assert.ok(region.size >= MIN_REGION_HEIGHT, '每区不低于最小高度')
    if (region.tabs.length === 0) assert.equal(region.activeTab, null)
    else assert.ok(region.activeTab !== null && region.tabs.includes(region.activeTab))
  }
}

test('默认布局：一个区装全部固定标签，选中审批', () => {
  const layout = defaultDockLayout()
  assert.equal(layout.regions.length, 1)
  assert.deepEqual(layout.regions[0].tabs, [...DOCK_TABS])
  assert.equal(layout.regions[0].activeTab, 'approval')
  assert.equal(layout.collapsed, false)
  assertHealthy(layout)
})

test('拖到下沿：在原区下面拆出新的一区', () => {
  const layout = splitRegion(defaultDockLayout(), 'tasks', 'r1')
  assert.deepEqual(
    layout.regions.map((region) => region.id),
    ['r1', 'r2'],
  )
  assert.deepEqual(layout.regions[1].tabs, ['tasks'])
  assert.equal(layout.regions[1].activeTab, 'tasks')
  assert.ok(!layout.regions[0].tabs.includes('tasks'))
  assertHealthy(layout)
})

test('上限四个：已经四区时再拆不动', () => {
  let layout = defaultDockLayout()
  layout = splitRegion(layout, 'tasks', 'r1')
  layout = splitRegion(layout, 'terminal', 'r2')
  layout = splitRegion(layout, 'outline', 'r3')
  assert.equal(layout.regions.length, MAX_REGIONS)
  const before = serializeDockLayout(layout)
  const after = splitRegion(layout, 'diff', layout.regions[0].id)
  assert.equal(after.regions.length, MAX_REGIONS)
  assert.equal(serializeDockLayout(after), before)
})

test('拖到已有区：合并过去，区数不变', () => {
  const twoRegions = splitRegion(defaultDockLayout(), 'tasks', 'r1')
  const merged = moveTab(twoRegions, 'tasks', 'r1')
  assert.equal(merged.regions.length, 1)
  assert.ok(merged.regions[0].tabs.includes('tasks'))
  assert.equal(merged.regions[0].activeTab, 'tasks')
  assertHealthy(merged)
})

test('拖走某区最后一个标签：该区自动收起', () => {
  const twoRegions = splitRegion(defaultDockLayout(), 'tasks', 'r1')
  assert.equal(twoRegions.regions.length, 2)
  // r2 只有一个标签，把它搬回 r1
  const collapsed = moveTab(twoRegions, 'tasks', 'r1')
  assert.equal(collapsed.regions.length, 1)
  assertHealthy(collapsed)
})

test('同一标签只在一处：反复搬动之后仍然成立', () => {
  let layout = splitRegion(defaultDockLayout(), 'diff', 'r1')
  layout = splitRegion(layout, 'terminal', layout.regions[1].id)
  layout = moveTab(layout, 'diff', layout.regions[0].id)
  layout = moveTab(layout, 'terminal', layout.regions[0].id)
  assert.equal(new Set(allTabs(layout)).size, allTabs(layout).length)
  assertHealthy(layout)
})

test('区内切换选中项', () => {
  const layout = selectTab(defaultDockLayout(), 'r1', 'diff')
  assert.equal(layout.regions[0].activeTab, 'diff')
  // 不在本区的标签不理会
  const untouched = selectTab(defaultDockLayout(), 'r1', 'terminal')
  assert.equal(untouched.regions[0].activeTab, 'terminal')
  assertHealthy(layout)
})

test('拖分隔条改高度、拖右栏改宽度：数值都归一在范围内', () => {
  const twoRegions = splitRegion(defaultDockLayout(), 'tasks', 'r1')
  const resized = setRegionSize(twoRegions, 'r1', 10)
  assertHealthy(resized)

  assert.equal(setDockWidth(defaultDockLayout(), 1).width, 14)
  assert.equal(setDockWidth(defaultDockLayout(), 99).width, 45)
  assert.equal(setDockCollapsed(defaultDockLayout(), true).collapsed, true)
})

test('序列化往返：区数、每区高度、宽度、折叠状态原样回来', () => {
  let layout = splitRegion(defaultDockLayout(), 'approval', 'r1')
  layout = selectTab(layout, 'r2', 'approval')
  layout = setDockWidth(layout, 31.5)
  layout = setDockCollapsed(layout, true)
  const restored = deserializeDockLayout(serializeDockLayout(layout))
  assert.deepEqual(restored, layout)
})

test('坏数据不许把界面带崩：一律退回到能用的形状', () => {
  for (const raw of [null, '', 'not json', '[]', '{"regions":3}', '{"regions":[]}']) {
    const layout = deserializeDockLayout(raw)
    assert.equal(layout.regions.length, 1)
    assert.deepEqual(layout.regions[0].tabs, [...DOCK_TABS])
  }
})

test('旧数据里的未知标签、重复标签、超量区都被收干净', () => {
  const raw = JSON.stringify({
    regions: [
      { id: 'r1', tabs: ['approval', 'nonsense', 'approval', 'tasks'], activeTab: 'nonsense', size: 20 },
      { id: 'r2', tabs: ['tasks', 'diff'], activeTab: 'diff', size: 20 },
      { id: 'r3', tabs: ['terminal'], activeTab: 'terminal', size: 20 },
      { id: 'r4', tabs: ['outline'], activeTab: 'outline', size: 20 },
      { id: 'r5', tabs: ['properties'], activeTab: 'properties', size: 20 },
    ],
    width: 999,
    collapsed: 'yes',
  })
  const layout = deserializeDockLayout(raw)
  assert.equal(layout.regions.length, MAX_REGIONS)
  assert.equal(layout.width, 45)
  assert.equal(layout.collapsed, false)
  // 未知标签丢掉，重复的只留第一次出现的那份
  assert.deepEqual(layout.regions[0].tabs, ['approval', 'tasks'])
  assert.deepEqual(layout.regions[1].tabs, ['diff'])
  assertHealthy(layout)
})

test('空区：数据里留着一个没有标签的区时，如实保留（界面显示拖放提示）', () => {
  const raw = JSON.stringify({
    regions: [
      { id: 'r1', tabs: [], activeTab: null, size: 50 },
      { id: 'r2', tabs: ['tasks'], activeTab: 'tasks', size: 50 },
    ],
    width: 26,
    collapsed: false,
  })
  const layout = deserializeDockLayout(raw)
  assert.equal(layout.regions.length, 2)
  assert.deepEqual(layout.regions[0], { id: 'r1', tabs: [], activeTab: null, size: 50 })
  assertHealthy(layout)
})
