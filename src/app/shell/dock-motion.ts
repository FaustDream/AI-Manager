// 底部 Dock 的动效纯函数：拖拽让位、悬停放大与让位。
//
// 从组件里抽出来是为了能单测：这几个函数看着只是算变换，但方向写反时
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

/** 指针正下方图标的放大量（相对静置尺寸）。再大就会盖住左右相邻图标露出来的部分。 */
const MAGNIFY = 0.42;
/** 衰减半径，单位是「一个图标宽」：约 3 个图标之外基本回到静置尺寸。 */
const RANGE = 1.6;

/**
 * macOS Dock 式放大：以指针横向位置为中心，每个图标按「自身中心到指针的距离」连续衰减。
 * `distances` 是各图标中心相对指针的横向偏移（px），`base` 是图标静置宽度（px）——
 * 衰减按宽度归一，窄窗口下图标变小，受影响的图标个数不变。
 */
export function dockMagnify(distances: readonly number[], base: number): number[] {
  if (!(base > 0)) return distances.map(() => 1);
  return distances.map((distance) => {
    const ratio = distance / (base * RANGE);
    return 1 + MAGNIFY * Math.exp(-(ratio * ratio));
  });
}

/**
 * 放大后的横向位移：每个图标多出来的宽度把它右侧的整体外推，整条 Dock 再围绕中心
 * 回拉总增量的一半——相邻图标的间距只会变大，不会叠在一起，整条也不会往一边偏。
 * 返回值与 `base` 同单位（px）。
 */
export function dockSpread(scales: readonly number[], base: number): number[] {
  const extra = scales.map((scale) => base * (scale - 1));
  const total = extra.reduce((sum, value) => sum + value, 0);
  // 写成 `0 - x` 而不是 `-x`：全为静置尺寸时得到 +0，而不是会被逐项比较挑出来的 -0
  let offset = 0 - total / 2;
  return extra.map((value) => {
    const shift = offset;
    offset += value;
    return shift;
  });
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
