/**
 * 输入框原生右键菜单（node --test 跑；Electron 只以类型出现）
 *
 * 两件事：可编辑目标给四项（剪切 / 复制 / 粘贴 / 全选，role 由 Chromium 执行），不可编辑目标不给；
 * editFlags 原样变成条目的 enabled。
 */

import assert from 'node:assert/strict'
import { test } from 'node:test'
import type { EditFlags } from 'electron'
import { editableContextMenu, editableContextMenuTemplate } from './editableContextMenu.ts'

const allEditable: EditFlags = {
  canUndo: true,
  canRedo: true,
  canCut: true,
  canCopy: true,
  canPaste: true,
  canDelete: true,
  canSelectAll: true,
  canEditRichly: true,
}

test('editable_target_gets_cut_copy_paste_select_all', () => {
  assert.deepEqual(editableContextMenu({ isEditable: true, editFlags: allEditable }), [
    { role: 'cut', label: '剪切', accelerator: 'CmdOrCtrl+X', enabled: true },
    { role: 'copy', label: '复制', accelerator: 'CmdOrCtrl+C', enabled: true },
    { role: 'paste', label: '粘贴', accelerator: 'CmdOrCtrl+V', enabled: true },
    { role: 'selectAll', label: '全选', accelerator: 'CmdOrCtrl+A', enabled: true },
  ])
})

test('non_editable_target_gets_no_menu', () => {
  assert.equal(editableContextMenu({ isEditable: false, editFlags: allEditable }), null)
})

test('empty_selection_disables_cut_and_copy_but_not_paste', () => {
  const entries = editableContextMenu({
    isEditable: true,
    editFlags: { ...allEditable, canCut: false, canCopy: false },
  })
  assert.deepEqual(
    entries?.map((entry) => [entry.role, entry.enabled]),
    [
      ['cut', false],
      ['copy', false],
      ['paste', true],
      ['selectAll', true],
    ],
  )
})

test('template_passes_role_label_accelerator_and_enabled_through', () => {
  const entries = editableContextMenu({ isEditable: true, editFlags: { ...allEditable, canPaste: false } }) ?? []
  assert.deepEqual(editableContextMenuTemplate(entries), [
    { role: 'cut', label: '剪切', accelerator: 'CmdOrCtrl+X', enabled: true },
    { role: 'copy', label: '复制', accelerator: 'CmdOrCtrl+C', enabled: true },
    { role: 'paste', label: '粘贴', accelerator: 'CmdOrCtrl+V', enabled: false },
    { role: 'selectAll', label: '全选', accelerator: 'CmdOrCtrl+A', enabled: true },
  ])
})