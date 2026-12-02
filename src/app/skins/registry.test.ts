import { describe, expect, it } from 'vitest';
import { getAccountLayout } from './registry';
import { SoftAccountLayout } from './soft';

describe('账号中心版式注册表', () => {
  it('柔和现代风使用专属骨架', () => {
    expect(getAccountLayout('soft')).toBe(SoftAccountLayout);
  });

  it('未指定主题时回落到同一骨架', () => {
    expect(getAccountLayout('')).toBe(SoftAccountLayout);
  });
});
