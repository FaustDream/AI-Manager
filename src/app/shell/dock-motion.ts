// 底部 Dock 的动效纯函数：让位距离与邻近放大。
//
// 从组件里抽出来是为了能单测：这两个函数看着只是算变换，但方向写反时
// 拖拽会「越拖越远」，而这种问题只有真拖一次才看得出来。
import { reorderIds } from '@/lib/ui-state';

/**
 * 拖拽时其他图标的让位：源项从 `from` 挪到 `to` 后，夹在中间的图标各让一个位宽。
 * `to` 是「移除源项之后」的目标下标，与 `reorderIds` 的语义一致。
 */
export function dockShift(index: number, from: number, to: number, step: number): number {
  if (from < 0 || to < 0 || from === to || step <= 0) return 0;
  if (from < to && index > from && index <= to) return -step;
  if (from > to && index >= to && index < from) return step;
  return 0;
}

/** macOS Dock 式邻近放大：以指针所在图标为中心，按距离指数衰减。 */
export function dockScale(index: number, hover: number): number {
  if (hover < 0 || index < 0) return 1;
  const distance = (index - hover) / 1.25;
  return 1 + 0.24 * Math.exp(-distance * distance);
}

/** 落点 → 拖动项移动后的下标；落点无效时返回 -1（不做让位动画）。 */
export function dropIndex(
  ids: readonly string[],
  dragging: string | null,
  target: string | null,
  before: boolean,
): number {
  if (!dragging || !target) return -1;
  const next = reorderIds(ids, dragging, target, before);
  return next ? next.indexOf(dragging) : -1;
}
