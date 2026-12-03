import { describe, expect, it } from 'vitest';
import type { CapabilityMatrix } from './types';
import { resolveCapability } from './capabilities';

function matrix(): CapabilityMatrix {
  return {
    features: [
      { key: 'login', label: '浏览器登录', hint: '' },
      { key: 'claim', label: '活动领取', hint: '' },
      { key: 'travel', label: '猫猫旅行', hint: '' },
    ],
    platforms: [
      {
        key: 'zcode',
        label: 'ZCode',
        cells: [
          { state: 'full', note: '' },
          { state: 'full', note: '' },
          { state: 'none', note: '没有旅行' },
        ],
      },
      {
        key: 'doubao',
        label: '豆包',
        cells: [
          { state: 'none', note: '不支持浏览器登录' },
          { state: 'none', note: '风控' },
          { state: 'none', note: '没有旅行' },
        ],
      },
    ],
    refresh_policies: [],
    limits: [],
  };
}

describe('平台能力判据', () => {
  it('矩阵没到时按可用处理，避免首屏按钮闪掉', () => {
    expect(resolveCapability(undefined, 'doubao', 'login')).toBe(true);
  });

  it('none 的格子不给按钮，full / partial 才可用', () => {
    const data = matrix();
    expect(resolveCapability(data, 'doubao', 'login')).toBe(false);
    expect(resolveCapability(data, 'zcode', 'claim')).toBe(true);
  });

  it('能力列查不到时按不支持处理，不给一个注定失败的动作', () => {
    expect(resolveCapability(matrix(), 'zcode', 'not_a_capability')).toBe(false);
  });
});
