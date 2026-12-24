/**
 * useBlockDrag — 块拖拽 Hook
 *
 * 基于 HTML5 Drag and Drop API 实现块拖拽移动。
 * 所有块对外平铺为一行行，拖拽只有 before / after 两种放置位置。
 * 落点只认装得下的位置（canAccept：列表项只能待在列表里、段落进不了列表、放不进自己的子树），
 * 装不下的不亮指示器；松手时 executeMove 按同一把尺子拒收。
 */

import { useCallback, useMemo, useRef, useState } from "react";
import type { BlockNodeView } from "@/api/generated/BlockNodeView";
import type { BlockAction } from "../core/actions";
import type { DragHandlers, DragState, DropTarget } from "../core/drag";
import { findBlockById, flattenTree, parentOf } from "../core/BlockOperations";
import { canAccept, isWithin } from "../core/node";

// ─── Hook 参数 ───

export interface UseBlockDragOptions {
  /** 获取当前块树快照 */
  getTree: () => BlockNodeView[];
  /** 拖拽完成时发出 action */
  onAction: (action: BlockAction) => void;
  /** 判断块是否处于折叠状态（保留接口，当前未使用） */
  isCollapsed: (blockId: string) => boolean;
}

// ─── Hook ───

export function useBlockDrag(options: UseBlockDragOptions) {
  // 将最新的 option 值保持在 ref 中，使回调可以稳定（不依赖外部变化）
  const getTreeRef = useRef(options.getTree)
  getTreeRef.current = options.getTree
  const onActionRef = useRef(options.onAction)
  onActionRef.current = options.onAction
  const isCollapsedRef = useRef(options.isCollapsed)
  isCollapsedRef.current = options.isCollapsed

  const [dragState, setDragState] = useState<DragState>({
    draggingBlockId: null,
    dropTarget: null,
  });

  /** 拖拽开始时的块 ID（通过 dataTransfer 持久化） */
  const dragBlockIdRef = useRef<string | null>(null);

  /**
   * 根据鼠标位置计算放置位置：上半区 → before，下半区 → after。
   */
  const computeDropPosition = useCallback(
    (e: React.DragEvent): 'before' | 'after' => {
      const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
      const midY = rect.top + rect.height / 2;
      return e.clientY < midY ? "before" : "after";
    },
    [],
  );

  // ─── 拖拽事件处理 ───

  const onDragStart = useCallback(
    (e: React.DragEvent, blockId: string) => {
      const tree = getTreeRef.current();
      const flat = flattenTree(tree);
      if (flat.length <= 1) {
        e.preventDefault();
        return;
      }

      dragBlockIdRef.current = blockId;
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", blockId);

      setDragState({ draggingBlockId: blockId, dropTarget: null });
    },
    [],
  );

  const onDragOver = useCallback(
    (e: React.DragEvent, targetBlockId: string) => {
      // 不接的位置也拦着：不 preventDefault，松手时浏览器会把拖柄里那段文字（块 id）当文字贴进正文
      e.preventDefault();
      e.stopPropagation();

      const dragBlockId = dragBlockIdRef.current;
      if (!dragBlockId || dragBlockId === targetBlockId) return;

      // 装不下的位置不亮指示器：列表项只能待在列表里、段落进不了列表，也不能放进自己的子树。
      // 落点照常收下这次松手（dropEffect 设成 none 浏览器就不发 drop 了，也就没处给提示）：
      // executeMove 拒收、树不动，编辑器说一句这里放不下
      const tree = getTreeRef.current();
      const moving = findBlockById(tree, dragBlockId);
      const target = findBlockById(tree, targetBlockId);
      const fits =
        moving !== null && target !== null && !isWithin(dragBlockId, target) && canAccept(parentOf(tree, targetBlockId), moving);
      if (!fits) {
        setDragState((prev) => (prev.dropTarget === null ? prev : { ...prev, dropTarget: null }));
        return;
      }

      const position = computeDropPosition(e);
      e.dataTransfer.dropEffect = "move";

      setDragState((prev) => {
        if (
          prev.dropTarget?.blockId === targetBlockId &&
          prev.dropTarget?.position === position
        ) {
          return prev;
        }
        return { draggingBlockId: dragBlockId, dropTarget: { blockId: targetBlockId, position } };
      });
    },
    [computeDropPosition],
  );

  const onDragLeave = useCallback((e: React.DragEvent, _blockId: string) => {
    // 只有离开当前块时才清除（不是进入子元素）
    const relatedTarget = e.relatedTarget as HTMLElement | null;
    const currentTarget = e.currentTarget as HTMLElement;
    if (relatedTarget && currentTarget.contains(relatedTarget)) {
      return;
    }

    setDragState((prev) => {
      if (prev.dropTarget?.blockId === _blockId) {
        return { ...prev, dropTarget: null };
      }
      return prev;
    });
  }, []);

  const onDrop = useCallback(
    (e: React.DragEvent, targetBlockId: string) => {
      e.preventDefault();
      e.stopPropagation();

      const dragBlockId = dragBlockIdRef.current;
      if (!dragBlockId || dragBlockId === targetBlockId) return;

      const position = computeDropPosition(e);
      const target: DropTarget = { blockId: targetBlockId, position };

      dragBlockIdRef.current = null;
      setDragState({ draggingBlockId: null, dropTarget: null });

      // 连子树一起挪。放进了它自己的子树时，命令什么都不做
      onActionRef.current({ type: 'move-block', blockId: dragBlockId, target });
    },
    [computeDropPosition],
  );

  const onDragEnd = useCallback(() => {
    dragBlockIdRef.current = null;
    setDragState({ draggingBlockId: null, dropTarget: null });
  }, []);

  const dragHandlers: DragHandlers = useMemo(() => ({
    onDragStart,
    onDragOver,
    onDragLeave,
    onDrop,
    onDragEnd,
  }), [onDragStart, onDragOver, onDragLeave, onDrop, onDragEnd]);

  return { dragState, dragHandlers };
}
