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

/** 拖动开始时冻结的一个槽位（相对视口的布局坐标，不含 transform）。 */
export interface DockSlotRect {
  id: string;
  left: number;
  right: number;
  center: number;
}

/**
 * 落点翻面的死区（px）。指针停在图标中心线上时，`before` 会在 true/false 间反复
 * 翻转；而「插到前一个还是后一个」直接决定整排让位是 0 还是整整一个位宽，
 * 于是拖动看起来在反复来回弹。死区把中心线附近变成一个「保持原判」的带。
 */
const FLIP_DEADZONE = 10;
/** 粘滞容差（px）：上一个落点仍覆盖指针时保持它，避免相邻槽位之间来回跳。 */
const STICKY_SLOP = 3;

/**
 * 拖动落点：在冻结槽位里找离指针最近的一个，返回它以及「插在它前面还是后面」。
 *
 * 只比横坐标，不读实时几何——图标让位会改 transform，拿实时 rect 做命中测试会
 * 「让位→指针下变空→撤销→弹回→又命中」自激抖动。指针落在图标之间的空隙时
 * 取最近槽而不是判成无落点：否则指针每扫过一条缝，整排让位就全撤一次。
 * 拖离整条 Dock 超过 `slack` 才视为「不要了」。
 *
 * `previous` 传入上一次的落点，用于两处防抖：粘滞（槽位内移动不换槽）与
 * 翻面死区（中心线附近不来回切前后）。没有它时退化为纯就近判定。
 */
export function nearestSlot(
  slots: readonly DockSlotRect[],
  x: number,
  excludeId: string,
  previous?: { id: string; before: boolean } | null,
  slack = 60,
): { id: string; before: boolean } | null {
  // 1) 粘滞：上一个落点仍罩着指针就继续用它。图标宽 46px，指针在同一个图标内
  //    移动时没必要换槽；只有越过它的边界才重新找最近的。
  let chosen: DockSlotRect | null = null;
  if (previous) {
    const held = slots.find((slot) => slot.id === previous.id);
    if (held && x >= held.left - STICKY_SLOP && x <= held.right + STICKY_SLOP) {
      chosen = held;
    }
  }

  let gap = 0;
  if (!chosen) {
    let nearestGap = Number.POSITIVE_INFINITY;
    for (const slot of slots) {
      // 源项原位仍占着空间，拿它当落点等于「没动」
      if (slot.id === excludeId) continue;
      const distance = x < slot.left ? slot.left - x : x > slot.right ? x - slot.right : 0;
      if (distance < nearestGap) {
        nearestGap = distance;
        chosen = slot;
      }
    }
    gap = nearestGap;
  }
  if (!chosen || gap > slack) return null;

  // 2) 翻面死区：同一个槽位里，只有明确越过中心线 ± 死区才改「前/后」。
  if (previous && previous.id === chosen.id) {
    const before = previous.before
      ? x <= chosen.center + FLIP_DEADZONE
      : x < chosen.center - FLIP_DEADZONE;
    return { id: chosen.id, before };
  }
  return { id: chosen.id, before: x < chosen.center };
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
