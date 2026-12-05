import { describe, expect, it } from 'vitest';
import type { AccountView } from '@/lib/types';
import {
  gateUsable,
  gateVisible,
  groupAccounts,
  groupActionsFor,
  presentationFor,
} from './platform-presentation';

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

  it('所有平台统一卡片容器版式', () => {
    expect(presentationFor('zcode', 'zcode').variant).toBe('cards');
    expect(presentationFor('workbuddy', 'workbuddy').variant).toBe('cards');
    expect(presentationFor('trae', 'trae').variant).toBe('cards');
    expect(presentationFor('zzz-unknown', 'zzz-unknown').variant).toBe('cards');
  });

  it('每个平台保留自己的积分割面', () => {
    expect(presentationFor('ima', 'ima').creditLabel).toBe('算力');
    expect(presentationFor('workbuddy', 'workbuddy').creditLabel).toBe('积分');
    expect(presentationFor('zcode', 'zcode').creditLabel).toBe('余额 / 配额');
  });
});

describe('平台行操作口径', () => {
  // 活动领取完全由能力矩阵决定，先关掉它，避免干扰其他平台的口径断言
  const allOn = (_platform: string, feature: string) => feature !== 'claim';
  const keys = (platform: string) =>
    groupActionsFor(platform, allOn, true).map((action) => action.key);
  const labels = (platform: string) =>
    groupActionsFor(platform, allOn, true).map((action) => action.label);

  it('设备绑定型只有重扫客户端，没有重新授权', () => {
    expect(keys('trae')).toEqual(['renew']);
  });

  it('Qoder 两版只能重扫客户端，能力表即使开了登录也不画重新授权', () => {
    expect(keys('qoder')).toEqual(['renew']);
    expect(keys('qoder_intl')).toEqual(['renew']);
  });

  it('重新授权不在组头：任何平台都不产生 reauth 组操作', () => {
    for (const platform of ['workbuddy', 'workbuddy_intl', 'zcode', 'qoder', 'doubao']) {
      expect(keys(platform)).not.toContain('reauth');
    }
  });

  it('豆包只有云端只读校验（校验 Cookie），没有重扫客户端', () => {
    expect(keys('doubao')).toEqual(['renew']);
    expect(labels('doubao')).toEqual(['校验 Cookie']);
  });

  it('ima 只有重扫客户端', () => {
    expect(keys('ima')).toEqual(['renew']);
    expect(labels('ima')).toEqual(['重扫客户端']);
  });

  it('ZCode 组头只有重扫 + 领取活动（重新授权归账号卡片）', () => {
    const withClaim = (platform: string, feature: string) =>
      feature === 'claim' ? platform === 'zcode' : true;
    expect(groupActionsFor('zcode', withClaim, true).map((a) => a.key)).toEqual([
      'renew',
      'claim',
    ]);
  });

  it('WorkBuddy 两版组头只有重扫', () => {
    expect(keys('workbuddy')).toEqual(['renew']);
    expect(keys('workbuddy_intl')).toEqual(['renew']);
  });

  it('整组没有启用账号时不画任何操作', () => {
    expect(groupActionsFor('zcode', allOn, false)).toEqual([]);
  });

  it('与能力矩阵取交集：平台关掉的能力不画', () => {
    const noRenew = (platform: string, feature: string) =>
      feature !== 'claim' && !(platform === 'ima' && feature === 'renew');
    expect(keys('ima')).toEqual(['renew']);
    expect(groupActionsFor('ima', noRenew, true).map((a) => a.key)).toEqual([]);
  });

  it('领取活动只由能力矩阵决定，新平台开了就自动出现', () => {
    const claimOnly = (platform: string, feature: string) =>
      platform === 'other' && feature === 'claim';
    expect(groupActionsFor('other', claimOnly, true).map((a) => a.key)).toEqual(['claim']);
  });
});

describe('功能开关两层判据', () => {
  const gates = {
    platforms: { workbuddy: { renew: false } },
    accounts: { 'workbuddy:a': { renew: false } },
  };

  it('平台总闸关掉：入口不显示，但账号开关仍独立保存', () => {
    expect(gateVisible(gates, 'workbuddy', 'renew')).toBe(false);
    expect(gateVisible(gates, 'workbuddy', 'reauth')).toBe(true);
    expect(gateVisible(gates, 'zcode', 'renew')).toBe(true);
  });

  it('账号开关关掉：只影响这个账号，别的账号照常可用', () => {
    expect(gateUsable(gates, 'workbuddy:a', 'renew')).toBe(false);
    expect(gateUsable(gates, 'workbuddy:b', 'renew')).toBe(true);
    expect(gateUsable(gates, 'workbuddy:a', 'reauth')).toBe(true);
  });

  it('没写过开关时按开处理', () => {
    expect(gateVisible(undefined, 'workbuddy', 'renew')).toBe(true);
    expect(gateUsable(undefined, 'workbuddy:a', 'renew')).toBe(true);
  });
});
