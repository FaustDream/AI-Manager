import { describe, expect, it } from 'vitest';
import type { ModelFreeQuota } from '@/lib/types';
import {
  DEEPSEEK_PROBE_MODEL,
  FREE_QUOTA_MODELS,
  freeQuotaModels,
  quotaLeft,
  quotaPayloadToLiveMap,
  quotaStatusText,
} from './quota-presentation';

const quota = (patch: Partial<ModelFreeQuota> = {}): ModelFreeQuota => ({
  model: 'hy4flash-free',
  label: 'Hy4 flash',
  percent: 30,
  resets_at: null,
  read_at: null,
  exhausted: false,
  ...patch,
});

describe('freeQuotaModels：国际版恢复 DeepSeek，国内版仍只有 Hy4', () => {
  it('国内版默认只一行 Hy4，不含 DeepSeek', () => {
    expect(FREE_QUOTA_MODELS).toEqual([{ label: 'Hy4 flash', probeModel: 'hy4flash-free' }]);
    expect(freeQuotaModels(false)).toEqual(FREE_QUOTA_MODELS);
    expect(freeQuotaModels(false).some((m) => m.probeModel === DEEPSEEK_PROBE_MODEL)).toBe(false);
  });

  it('国际版两行：Hy4 + DeepSeek，probeModel 与后端一致', () => {
    expect(freeQuotaModels(true)).toEqual([
      { label: 'Hy4 flash', probeModel: 'hy4flash-free' },
      { label: 'DeepSeek V4.1 Flash', probeModel: DEEPSEEK_PROBE_MODEL },
    ]);
  });
});

describe('quotaLeft：percent 是已用百分比', () => {
  it('剩余 = 100 - 已用', () => {
    expect(quotaLeft(quota({ percent: 30 }), 0)).toBe(70);
    expect(quotaLeft(quota({ percent: 100 }), 0)).toBe(0);
  });

  it('异常 percent 夹在 0–100 之间，不画出界的进度条', () => {
    expect(quotaLeft(quota({ percent: -5 }), 0)).toBe(100);
    expect(quotaLeft(quota({ percent: 120 }), 0)).toBe(0);
  });

  it('已用完（429）即使 resets_at 已过也保持 0%', () => {
    const q = quota({ percent: 100, exhausted: true, resets_at: 1_000 });
    expect(quotaLeft(q, 2_000)).toBe(0);
  });

  it('未用完但 resets_at 已过的快照按无读数处理', () => {
    expect(quotaLeft(quota({ percent: 30, resets_at: 1_000 }), 2_000)).toBeNull();
  });

  it('没有读数返回 null', () => {
    expect(quotaLeft(null, 0)).toBeNull();
    expect(quotaLeft(undefined, 0)).toBeNull();
  });
});

describe('quotaStatusText：按有无读数判断，不按模型预设', () => {
  const now = 1_000_000;

  it('有读数显示剩余百分比与重置倒计时', () => {
    const q = quota({ percent: 40, resets_at: now + 3_600_000 });
    expect(quotaStatusText({ free: q, left: 60, now })).toBe('剩余 60% · 1小时0分钟后重置');
  });

  it('已用完且带重置时刻：文案含倒计时', () => {
    const q = quota({ percent: 100, exhausted: true, resets_at: now + 3_600_000 });
    expect(quotaStatusText({ free: q, left: 0, now })).toBe('剩余 0%（已用完 · 1小时0分钟后重置）');
  });

  it('已用完但 429 没带重置时刻：只标注（已用完）', () => {
    const q = quota({ percent: 100, exhausted: true, resets_at: null });
    expect(quotaStatusText({ free: q, left: 0, now })).toBe('剩余 0%（已用完）');
  });

  it('无读数一律提示点刷新', () => {
    expect(quotaStatusText({ free: undefined, left: null, now })).toBe('点刷新获取实时额度');
  });

  it('DeepSeek（国际版）无读数也提示刷新，不按模型预设平台未提供', () => {
    const q = quota({
      model: DEEPSEEK_PROBE_MODEL,
      label: 'DeepSeek V4.1 Flash',
      percent: 30,
      resets_at: 1_000,
    });
    expect(quotaStatusText({ free: q, left: null, now })).toBe('点刷新获取实时额度');
  });

  it('过期快照不显示成当前用量', () => {
    expect(
      quotaStatusText({ free: quota({ percent: 30, resets_at: 1_000 }), left: null, now }),
    ).toBe('点刷新获取实时额度');
  });
});

describe('quotaPayloadToLiveMap：SSE 分组载荷 → 界面按 iid|模型索引', () => {
  it('按 label 映射到 probeModel，同一账号两个模型各占一行', () => {
    const hy4 = quota({ model: 'hy4-flash-free', label: 'Hy4 flash', percent: 20 });
    const ds = quota({
      model: 'deepseek-v4.1-flash',
      label: 'DeepSeek V4.1 Flash',
      percent: 40,
    });
    expect(quotaPayloadToLiveMap({ iid1: [hy4, ds] })).toEqual({
      'iid1|hy4flash-free': hy4,
      'iid1|deepseek-v4.1-flash': ds,
    });
  });

  it('Hy4 的免费/付费写法归一到同一行', () => {
    const hy4 = quota({ model: 'hy4-flash-free', label: 'Hy4 flash', percent: 20 });
    expect(quotaPayloadToLiveMap({ iid1: [hy4] })).toEqual({ 'iid1|hy4flash-free': hy4 });
  });

  it('国际版 DeepSeek 单独推送也能映射，不因国内版只显示 Hy4 而丢读数', () => {
    const ds = quota({
      model: DEEPSEEK_PROBE_MODEL,
      label: 'DeepSeek V4.1 Flash',
      percent: 40,
    });
    expect(quotaPayloadToLiveMap({ iid1: [ds] })).toEqual({
      'iid1|deepseek-v4.1-flash': ds,
    });
  });

  it('只产出 payload 里出现的账号，不出现的账号不留键', () => {
    const hy4 = quota({ label: 'Hy4 flash' });
    expect(quotaPayloadToLiveMap({ iid2: [hy4] })).toEqual({ 'iid2|hy4flash-free': hy4 });
  });

  it('未知 label 与脏数据不写入也不抛错', () => {
    expect(quotaPayloadToLiveMap({ iid1: [quota({ label: '其它模型' })] })).toEqual({});
    expect(quotaPayloadToLiveMap({ iid1: null as never })).toEqual({});
  });
});
