import { describe, expect, it } from 'vitest';
import { getAccountLayout } from './registry';
import { SoftAccountLayout } from './soft';

describe('账号中心版式注册表', () => {
  it('未指定主题时回落到同一骨架', () => {
    expect(getAccountLayout('')).toBe(SoftAccountLayout);
  });

  it('未登记的主题也回落，不返回空骨架导致白屏', () => {
    expect(getAccountLayout('unknown' as 'soft')).toBe(SoftAccountLayout);
  });
});
