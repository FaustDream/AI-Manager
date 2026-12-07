import { describe, expect, it } from 'vitest';
import { exportTargetCount } from './export-state';

describe('exportTargetCount', () => {
  it('按当前筛选取数', () => {
    expect(exportTargetCount('filtered', 12, 3)).toBe(12);
  });

  it('按勾选范围取数', () => {
    expect(exportTargetCount('selected', 12, 3)).toBe(3);
  });

  it('空范围取 0，用于禁用导出', () => {
    expect(exportTargetCount('filtered', 0, 0)).toBe(0);
  });
});
