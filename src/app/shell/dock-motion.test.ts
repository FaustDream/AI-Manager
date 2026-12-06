import { describe, expect, it } from 'vitest';
import { dockMagnify, dockShift, dockSpread, dropIndex } from './dock-motion';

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
