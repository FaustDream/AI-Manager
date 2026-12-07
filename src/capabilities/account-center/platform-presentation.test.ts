import { describe, expect, it } from 'vitest';
import type { AccountView } from '@/lib/types';
import {
  checkinIsAutomatic,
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

  it('只有 Trae / ima 的签到随账号自动参与', () => {
    expect(checkinIsAutomatic('trae')).toBe(true);
    expect(checkinIsAutomatic('ima')).toBe(true);
    for (const key of ['workbuddy', 'workbuddy_intl', 'qoder', 'zcode', 'doubao', '']) {
      expect(checkinIsAutomatic(key)).toBe(false);
    }
  });
});

describe('平台行操作口径', () => {
  const allOn = () => true;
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

  it('ZCode 组头只有重扫：活动领取连同验证码在 ZCode 账号库自己的工具条里', () => {
    expect(keys('zcode')).toEqual(['renew']);
  });

  it('活动领取不再出现在任何平台的组头，即使能力矩阵开着', () => {
    const claimOn = (platform: string, feature: string) =>
      feature === 'claim' || (platform === 'workbuddy' && feature === 'renew');
    for (const platform of ['zcode', 'workbuddy', 'other']) {
      expect(groupActionsFor(platform, claimOn, true).map((a) => a.key)).not.toContain('claim');
    }
    // 能力矩阵只开着领取时，没有其它能力的平台一个入口都不画
    expect(groupActionsFor('zcode', claimOn, true)).toEqual([]);
    expect(groupActionsFor('other', claimOn, true)).toEqual([]);
  });

  it('WorkBuddy 两版组头：重扫 + 刷新全部额度', () => {
    expect(keys('workbuddy')).toEqual(['renew', 'quota']);
    expect(keys('workbuddy_intl')).toEqual(['renew', 'quota']);
    expect(labels('workbuddy')).toEqual(['重扫客户端', '刷新全部额度']);
  });

  it('刷新全部额度只属于 WorkBuddy 两版，其余平台不画', () => {
    for (const platform of ['zcode', 'qoder', 'qoder_intl', 'trae', 'doubao', 'ima', 'other']) {
      expect(keys(platform)).not.toContain('quota');
    }
  });

  it('刷新全部额度不看能力矩阵：矩阵里连重扫都没有时它仍在', () => {
    const nothing = () => false;
    expect(groupActionsFor('workbuddy', nothing, true).map((a) => a.key)).toEqual(['quota']);
  });

  it('整组没有启用账号时不画任何操作', () => {
    expect(groupActionsFor('zcode', allOn, false)).toEqual([]);
  });

  it('与能力矩阵取交集：平台关掉的能力不画', () => {
    const noRenew = (platform: string, feature: string) =>
      !(platform === 'ima' && feature === 'renew');
    expect(keys('ima')).toEqual(['renew']);
    expect(groupActionsFor('ima', noRenew, true).map((a) => a.key)).toEqual([]);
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
    // 刷新全部额度在设置页没有对应开关，同样按开处理
    expect(gateVisible(gates, 'workbuddy', 'quota')).toBe(true);
    expect(gateUsable(gates, 'workbuddy:a', 'quota')).toBe(true);
  });
});
