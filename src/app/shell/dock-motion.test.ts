import { describe, expect, it } from 'vitest';
import { dockMagnify, dockShift, dockSpread, dropIndex, nearestSlot } from './dock-motion';

describe('nearestSlot', () => {
  // 三个 46px 图标，间隔 6px：[0,46] [52,98] [104,150]
  const slots = [
    { id: 'a', left: 0, right: 46, center: 23 },
    { id: 'b', left: 52, right: 98, center: 75 },
    { id: 'c', left: 104, right: 150, center: 127 },
  ];

  it('落在图标内部时取该图标，按中心分前后', () => {
    expect(nearestSlot(slots, 10, 'a')).toEqual({ id: 'b', before: true });
    expect(nearestSlot(slots, 90, 'a')).toEqual({ id: 'b', before: false });
  });

  it('落在图标之间的空隙仍给最近槽，不判成无落点', () => {
    // 46~52 是 b 左侧的 6px 缝：旧实现用 elementFromPoint 会命中 null，
    // 整排让位瞬间撤销再恢复，拖动看起来一顿一顿。
    expect(nearestSlot(slots, 49, 'a')).toEqual({ id: 'b', before: true });
    expect(nearestSlot(slots, 103, 'a')).toEqual({ id: 'c', before: true });
  });

  it('跳过拖动源自己的槽位', () => {
    // 指针停在 b 正中，但 b 是被拖的那项：应落到最近的邻居而不是返回自己
    const hit = nearestSlot(slots, 75, 'b');
    expect(hit).not.toBeNull();
    expect(hit!.id).not.toBe('b');
  });

  it('拖离整条 Dock 超过阈值才算无落点', () => {
    expect(nearestSlot(slots, 150 + 59, 'a')).not.toBeNull();
    expect(nearestSlot(slots, 150 + 61, 'a')).toBeNull();
    expect(nearestSlot(slots, 0 - 61, 'b')).toBeNull();
  });

  it('只有一项且被排除时返回 null', () => {
    expect(nearestSlot([slots[0]], 10, 'a')).toBeNull();
  });

  it('中心线附近不翻面：死区内的抖动保持原判', () => {
    const prev = { id: 'b', before: true };
    // b 的中心是 75；+10 以内仍算「插到前面」
    expect(nearestSlot(slots, 76, 'a', prev)).toEqual({ id: 'b', before: true });
    expect(nearestSlot(slots, 84, 'a', prev)).toEqual({ id: 'b', before: true });
    // 越过死区才翻到后面
    expect(nearestSlot(slots, 86, 'a', prev)).toEqual({ id: 'b', before: false });
    // 反向同理：已是「后面」时要越过 center-10 才翻回
    const after = { id: 'b', before: false };
    expect(nearestSlot(slots, 66, 'a', after)).toEqual({ id: 'b', before: false });
    expect(nearestSlot(slots, 64, 'a', after)).toEqual({ id: 'b', before: true });
  });

  it('粘滞：上一个落点仍罩着指针时不换槽', () => {
    // 指针在 b 的右边缘 97（c 从 104 开始，最近仍是 b）——换个场景：
    // 指针停在 b 内部偏右处，previous 是 b，应保持 b 而不是跳到 c
    const prev = { id: 'b', before: false };
    expect(nearestSlot(slots, 97, 'a', prev)).toEqual({ id: 'b', before: false });
    // 越过 b 的右边界 + 容差后才重新就近选择
    expect(nearestSlot(slots, 102, 'a', prev)).toEqual({ id: 'c', before: true });
  });

  it('没有 previous 时退化为纯就近判定', () => {
    expect(nearestSlot(slots, 76, 'a')).toEqual({ id: 'b', before: false });
  });
});

describe('dockShift', () => {
  it('向右拖：中间的图标各向左让一个位宽', () => {
    // [A, B, C, D]，把 A 拖到 D 之后（下标 2）
    expect([0, 1, 2, 3].map((i) => dockShift(i, 0, 2, 44))).toEqual([0, -44, -44, 0]);
  });

  it('向左拖：中间的图标各向右让一个位宽', () => {
    expect([0, 1, 2, 3].map((i) => dockShift(i, 3, 1, 44))).toEqual([0, 44, 44, 0]);
  });

  it('相邻换位只挪一个图标', () => {
    expect([0, 1, 2].map((i) => dockShift(i, 0, 1, 40))).toEqual([0, -40, 0]);
    expect([0, 1, 2].map((i) => dockShift(i, 2, 1, 40))).toEqual([0, 40, 0]);
  });

  it('没有有效落点时不让位', () => {
    expect(dockShift(1, -1, 2, 44)).toBe(0);
    expect(dockShift(1, 2, 2, 44)).toBe(0);
    expect(dockShift(1, 0, 2, 0)).toBe(0);
  });
});

describe('dockMagnify', () => {
  it('指针正下方放大最多，左右对称、越远越小', () => {
    const [center, right] = dockMagnify([0, 46], 46);
    expect(center).toBeCloseTo(1.42, 5);
    expect(dockMagnify([-46], 46)[0]).toBeCloseTo(right);
    const far = dockMagnify([46 * 4], 46)[0];
    expect(right).toBeGreaterThan(far);
    expect(far).toBeGreaterThan(1);
  });

  it('衰减按图标宽度归一：窄窗口下相隔同样个数放大相同', () => {
    expect(dockMagnify([36], 36)[0]).toBeCloseTo(dockMagnify([46], 46)[0], 10);
  });

  it('图标宽度非法时保持静置尺寸', () => {
    expect(dockMagnify([0, -46, 92], 0)).toEqual([1, 1, 1]);
  });
});

describe('dockSpread', () => {
  const base = 46;
  const gap = 6;

  it('都是静置尺寸时不动', () => {
    expect(dockSpread([1, 1, 1], base)).toEqual([0, 0, 0]);
  });

  it('放大的图标把右侧外推，相邻间距不会变小', () => {
    const scales = dockMagnify([-base * 2, -base, 0, base, base * 2], base);
    const shifts = dockSpread(scales, base);
    for (let i = 0; i < scales.length - 1; i++) {
      // 新间距 = 静态间距 + 两项位移差 − 左侧项多出的宽度
      const spacing = gap + (shifts[i + 1] - shifts[i]) - base * (scales[i] - 1);
      expect(spacing).toBeGreaterThanOrEqual(gap - 1e-9);
    }
  });

  it('整条 Dock 围绕中心对称外扩', () => {
    const scales = dockMagnify([-base, 0, base], base);
    const shifts = dockSpread(scales, base);
    const last = scales.length - 1;
    // 左端外扩 = −最左项位移；右端外扩 = 最右项位移 + 它多出的宽度
    expect(-shifts[0]).toBeCloseTo(shifts[last] + base * (scales[last] - 1), 9);
  });

  it('只有中间放大时，两侧分别向外让开', () => {
    const [left, , right] = dockSpread([1, 1.4, 1], base);
    expect(left).toBeCloseTo(-base * 0.2, 9);
    expect(right).toBeCloseTo(base * 0.2, 9);
  });
});

describe('dropIndex', () => {
  const ids = ['a', 'b', 'c', 'd'];

  it('前后半区给出不同的落点下标', () => {
    expect(dropIndex(ids, 'a', 'c', true)).toBe(1);
    expect(dropIndex(ids, 'a', 'c', false)).toBe(2);
  });

  it('没有拖动或落点无效时返回 -1', () => {
    expect(dropIndex(ids, null, 'c', true)).toBe(-1);
    expect(dropIndex(ids, 'a', null, true)).toBe(-1);
    expect(dropIndex(ids, 'a', 'a', true)).toBe(-1);
    expect(dropIndex(ids, 'a', 'missing', true)).toBe(-1);
  });
});
