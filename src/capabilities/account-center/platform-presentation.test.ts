import { describe, expect, it } from 'vitest';
import type { AccountView } from '@/lib/types';
import { groupAccounts, presentationFor } from './platform-presentation';

const row = (iid: string, platform: string, label: string): AccountView =>
  ({ iid, platform, platform_label: label }) as AccountView;

describe('账号中心平台分组', () => {
  it('按平台聚合且保持首次出现顺序', () => {
    const groups = groupAccounts([
      row('a', 'workbuddy', 'WorkBuddy 国内版'),
      row('b', 'zcode', 'ZCode'),
      row('c', 'workbuddy', 'WorkBuddy 国内版'),
    ]);
    expect(groups.map((g) => g.key)).toEqual(['workbuddy', 'zcode']);
    expect(groups[0].rows.map((r) => r.iid)).toEqual(['a', 'c']);
  });

  it('WorkBuddy 国内/国际按 iid 后缀拆成两组', () => {
    const groups = groupAccounts([
      row('a', 'workbuddy', 'WorkBuddy 国内版'),
      row('b@intl', 'workbuddy', 'WorkBuddy 国际版'),
    ]);
    expect(groups.map((g) => g.key)).toEqual(['workbuddy', 'workbuddy_intl']);
  });

  it('每个平台可单独指定版式与积分割面', () => {
    expect(presentationFor('zcode', 'zcode').variant).toBe('cards');
    expect(presentationFor('ima', 'ima').creditLabel).toBe('算力');
    expect(presentationFor('workbuddy', 'workbuddy').variant).toBe('rows');
  });
});
