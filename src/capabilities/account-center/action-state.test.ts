import { describe, expect, it } from 'vitest';
import type { FeatureCell, FeatureMatrix } from '@/lib/types';
import { resolveAction, resolveToolbarActions } from './action-state';

type CellInput = Partial<Pick<FeatureCell, 'available' | 'enabled' | 'note'>>;

const featureKeys = ['checkin', 'credits', 'renew'];

function matrixOf(rows: Record<string, Record<string, CellInput>>): FeatureMatrix {
  return {
    features: featureKeys.map((key) => ({ key, label: key, hint: '' })),
    platforms: Object.entries(rows).map(([key, row]) => ({
      key,
      label: key,
      cells: featureKeys.map((feature) => ({
        available: row[feature]?.available ?? false,
        enabled: row[feature]?.enabled ?? false,
        note: row[feature]?.note ?? `${key} 不支持 ${feature}`,
      })),
    })),
  };
}

describe('账号中心动作三态', () => {
  it('读不到矩阵时按可用处理，避免一次请求失败就藏掉入口', () => {
    expect(resolveAction(undefined, 'checkin', ['workbuddy'])).toEqual({
      state: 'ready',
      reason: '',
    });
  });

  it('签到只看 checkin：国际版没有签到，即使能查积分也隐藏', () => {
    const matrix = matrixOf({
      workbuddy_intl: {
        checkin: { available: false, enabled: false, note: '国际版没有签到玩法' },
        credits: { available: true, enabled: true },
      },
    });
    const all = resolveToolbarActions(matrix, ['workbuddy_intl']);
    expect(all.checkin.state).toBe('hidden');
    expect(all.checkin.reason).toBe('国际版没有签到玩法');
    expect(all.credits.state).toBe('ready');
  });

  it('刷新积分只看 credits：ZCode 没有签到也能刷积分', () => {
    const matrix = matrixOf({
      zcode: {
        checkin: { available: false, enabled: false, note: '没有签到玩法' },
        credits: { available: true, enabled: true },
      },
    });
    expect(resolveAction(matrix, 'credits', ['zcode']).state).toBe('ready');
  });

  it('平台支持但用户关掉了 → 保留按钮并给出可操作的原因', () => {
    const matrix = matrixOf({
      workbuddy: { credits: { available: true, enabled: false } },
    });
    const result = resolveAction(matrix, 'credits', ['workbuddy']);
    expect(result.state).toBe('disabled');
    expect(result.reason).toContain('设置');
  });

  it('当前平台全都没有这个能力 → 隐藏，不摆必然失败的按钮', () => {
    const matrix = matrixOf({
      workbuddy_intl: {
        renew: { available: false, enabled: false, note: '客户端没有可重扫的登录态' },
      },
    });
    const result = resolveAction(matrix, 'refresh-credentials', ['workbuddy_intl']);
    expect(result.state).toBe('hidden');
    expect(result.reason).toBe('客户端没有可重扫的登录态');
  });

  it('刷新凭据只看 renew 一列，不受签到与积分开关影响', () => {
    const matrix = matrixOf({
      workbuddy: {
        checkin: { available: true, enabled: true },
        credits: { available: true, enabled: true },
        renew: { available: false, enabled: false, note: '没有可重扫登录态' },
      },
    });
    const all = resolveToolbarActions(matrix, ['workbuddy']);
    expect(all.checkin.state).toBe('ready');
    expect(all.credits.state).toBe('ready');
    expect(all['refresh-credentials'].state).toBe('hidden');
  });

  it('没有账号时按全平台判断，首次进入仍能拉一次余额', () => {
    const matrix = matrixOf({
      doubao: { credits: { available: true, enabled: true } },
    });
    expect(resolveAction(matrix, 'credits', []).state).toBe('ready');
  });

  it('矩阵缺列时按可用处理（老后端兼容）', () => {
    const matrix = matrixOf({ workbuddy: {} });
    matrix.features = matrix.features.filter((f) => f.key !== 'renew');
    expect(resolveAction(matrix, 'refresh-credentials', ['workbuddy']).state).toBe('ready');
  });
});
