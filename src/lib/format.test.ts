// 前端第一条测试：时间/数值格式化的纯函数契约。
// 「按本地时区显示」测的是格式化函数自身，真正产出展示文本的也是这里，
// 所以契约落在这一层（TZ 由 vitest.config.ts 固定）。
import { describe, expect, it } from 'vitest';
import {
  fmtAmount,
  fmtCountdown,
  fmtCreditFull,
  fmtDelta,
  fmtSize,
  fmtTime,
  fmtTokens,
  fmtTokensExact,
  fmtTokensShort,
} from './format';

describe('fmtCountdown', () => {
  const now = Date.UTC(2026, 11, 4, 0, 0, 0);

  it('按「N小时M分钟后重置」给出倒计时，与客户端卡片一致', () => {
    expect(fmtCountdown(now + (23 * 60 + 8) * 60_000, now)).toBe('23小时8分钟后重置');
  });

  it('不足一小时只给分钟', () => {
    expect(fmtCountdown(now + 35 * 60_000, now)).toBe('35分钟后重置');
  });

  it('已过时刻给确切口径而不是模糊的「即将重置」', () => {
    expect(fmtCountdown(now - 1000, now)).toBe('10分钟内重置');
    expect(fmtCountdown(null, now)).toBe('—');
  });
});

describe('fmtTime', () => {
  it('按本地时区渲染为 MM-DD HH:mm（TZ 固定 Asia/Shanghai）', () => {
    // 2026-10-30T14:00:00Z + 08:00 = 22:00
    expect(fmtTime(Date.UTC(2026, 9, 30, 14, 0, 0))).toBe('10-30 22:00');
    expect(fmtTime('2026-10-30T14:00:00Z')).toBe('10-30 22:00');
  });

  it('跨日按本地日期取值', () => {
    // 2026-10-30T18:00:00Z + 08:00 = 10-31 02:00
    expect(fmtTime(Date.UTC(2026, 9, 30, 18, 0, 0))).toBe('10-31 02:00');
  });

  it('空值与非法输入显示占位符', () => {
    expect(fmtTime(null)).toBe('—');
    expect(fmtTime(undefined)).toBe('—');
    expect(fmtTime('')).toBe('—');
    expect(fmtTime('not-a-date')).toBe('—');
  });
});

describe('fmtSize / fmtAmount / fmtDelta', () => {
  it('大小按 1024 进制换单位', () => {
    expect(fmtSize(0)).toBe('0 B');
    expect(fmtSize(2048)).toBe('2.0 KB');
    expect(fmtSize(5 * 1024 * 1024)).toBe('5.0 MB');
    expect(fmtSize(null)).toBe('—');
  });

  it('金额过万/过亿换中文单位', () => {
    expect(fmtAmount(12.5)).toBe('12.5');
    expect(fmtAmount(12_000)).toBe('1.2万');
    expect(fmtAmount(120_000_000)).toBe('1.2亿');
    expect(fmtAmount(null)).toBe('—');
  });

  it('整数不带小数、带分保留两位：两全其美', () => {
    expect(fmtAmount(2446)).toBe('2446');
    expect(fmtAmount(0)).toBe('0');
    expect(fmtAmount(1417.84)).toBe('1417.84');
    expect(fmtAmount(-3)).toBe('-3');
    expect(fmtAmount(9683.4)).toBe('9683.4');
  });

  it('增量带正号', () => {
    expect(fmtDelta(3)).toBe('+3');
    expect(fmtDelta(-3)).toBe('-3');
    expect(fmtDelta(2.5)).toBe('+2.5');
    expect(fmtDelta(null)).toBe('—');
  });
});

describe('fmtCreditFull（积分完整值）', () => {
  it('固定两位小数、不换万/亿：账号中心逐位对账', () => {
    expect(fmtCreditFull(10100)).toBe('10100.00');
    expect(fmtCreditFull(3473.7)).toBe('3473.70');
    expect(fmtCreditFull(60.5)).toBe('60.50');
    expect(fmtCreditFull(0)).toBe('0.00');
  });

  it('负数与空值按同一口径', () => {
    expect(fmtCreditFull(-3.1)).toBe('-3.10');
    expect(fmtCreditFull(null)).toBe('—');
    expect(fmtCreditFull(undefined)).toBe('—');
  });
});

describe('fmtTokens', () => {
  it('过亿换算成亿，过万换算成万', () => {
    expect(fmtTokens(304_000_000)).toBe('3.04亿');
    expect(fmtTokens(2_111_000_000)).toBe('21.11亿');
    expect(fmtTokens(193_456_789)).toBe('1.93亿');
    expect(fmtTokens(12_345)).toBe('1.23万');
  });

  it('不足一万保持原数，空值占位', () => {
    expect(fmtTokens(9_876)).toBe('9876');
    expect(fmtTokens(0)).toBe('0');
    expect(fmtTokens(null)).toBe('—');
  });

  it('精确值带千分位，便于悬浮看原数', () => {
    expect(fmtTokensExact(193_456_789)).toBe('193,456,789');
    expect(fmtTokensExact(0)).toBe('0');
    expect(fmtTokensExact(null)).toBe('—');
  });

  it('刻度用短单位：去掉多余的 0', () => {
    expect(fmtTokensShort(800_000_000)).toBe('8亿');
    expect(fmtTokensShort(250_000_000)).toBe('2.5亿');
    expect(fmtTokensShort(50_000_000)).toBe('5000万');
    expect(fmtTokensShort(0)).toBe('0');
  });
});
