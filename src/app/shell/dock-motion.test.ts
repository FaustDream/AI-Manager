import { describe, expect, it } from 'vitest';
import { dockScale, dockShift, dropIndex } from './dock-motion';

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

describe('dockScale', () => {
  it('指针所在图标放大最多，左右对称衰减', () => {
    expect(dockScale(2, 2)).toBeCloseTo(1.24, 5);
    expect(dockScale(1, 2)).toBe(dockScale(3, 2));
    expect(dockScale(1, 2)).toBeGreaterThan(dockScale(0, 2));
    expect(dockScale(0, 2)).toBeGreaterThan(1);
  });

  it('没有指针或非法下标时保持原尺寸', () => {
    expect(dockScale(2, -1)).toBe(1);
    expect(dockScale(-1, 2)).toBe(1);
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
