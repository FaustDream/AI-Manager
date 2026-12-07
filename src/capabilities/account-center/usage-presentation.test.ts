// 用量视图的文字口径：数量级缩写、千分位、命中率边界、平台积分批次消耗、日期标签。
import { describe, expect, it } from 'vitest';
import { cacheHitRate, creditUsed, dayLabel, fmtCount, fmtToken } from './usage-presentation';

describe('fmtToken：token 按亿/万缩写', () => {
  it('亿级保留 1 位小数', () => {
    expect(fmtToken(937481725)).toBe('9.4 亿');
    expect(fmtToken(1e8)).toBe('1.0 亿');
  });

  it('万级保留 1 位小数', () => {
    expect(fmtToken(50000)).toBe('5.0 万');
    expect(fmtToken(12345)).toBe('1.2 万');
  });

  it('不足一万走千分位', () => {
    expect(fmtToken(3842)).toBe('3,842');
    expect(fmtToken(0)).toBe('0');
  });

  it('非法值给占位符，不漏 NaN / Infinity', () => {
    expect(fmtToken(Number.NaN)).toBe('—');
    expect(fmtToken(Number.POSITIVE_INFINITY)).toBe('—');
  });
});

describe('fmtCount：整数千分位', () => {
  it('按三位分组', () => {
    expect(fmtCount(3842)).toBe('3,842');
    expect(fmtCount(1234567)).toBe('1,234,567');
  });

  it('0 与非法值', () => {
    expect(fmtCount(0)).toBe('0');
    expect(fmtCount(Number.NaN)).toBe('—');
  });
});

describe('cacheHitRate：缓存命中率', () => {
  it('input 为 0 时无意义，返回 null', () => {
    expect(cacheHitRate(0, 0)).toBeNull();
    expect(cacheHitRate(0, 100)).toBeNull();
  });

  it('正常比例', () => {
    expect(cacheHitRate(1000, 250)).toBeCloseTo(0.25);
    expect(cacheHitRate(1000, 1000)).toBe(1);
  });

  it('边界 clamp 到 0–1：脏数据不会画出超过 100%', () => {
    expect(cacheHitRate(100, 300)).toBe(1);
    expect(cacheHitRate(100, -50)).toBe(0);
  });

  it('非法读数返回 null', () => {
    expect(cacheHitRate(Number.NaN, 100)).toBeNull();
    expect(cacheHitRate(Number.POSITIVE_INFINITY, 100)).toBeNull();
    expect(cacheHitRate(100, Number.NaN)).toBeNull();
  });
});

describe('creditUsed：平台积分消耗（发放 − 剩余）', () => {
  it('多包聚合：逐包相减后求和', () => {
    expect(
      creditUsed([
        { size: 100, remain: 40 },
        { size: 50, remain: 10 },
      ]),
    ).toBe(100);
  });

  it('负数饱和：剩余大于发放的包记 0，不倒扣其他包', () => {
    expect(
      creditUsed([
        { size: 100, remain: 150 },
        { size: 50, remain: 20 },
      ]),
    ).toBe(30);
  });

  it('null / NaN / Infinity 读数跳过，合计不会变成 NaN', () => {
    expect(
      creditUsed([
        { size: 100, remain: null as unknown as number },
        { size: Number.NaN, remain: 10 },
        { size: 50, remain: 20 },
        { size: Number.POSITIVE_INFINITY, remain: 0 },
        null as unknown as { size: number; remain: number },
      ]),
    ).toBe(30);
  });

  it('负数脏值跳过，不把已用算虚高', () => {
    expect(
      creditUsed([
        { size: -50, remain: 10 },
        { size: 100, remain: -50 },
        { size: 100, remain: 40 },
      ]),
    ).toBe(60);
  });

  it('remain = 0 是合法的整包耗尽，消耗等于发放', () => {
    expect(creditUsed([{ size: 100, remain: 0 }])).toBe(100);
  });

  it('空数组得 0', () => {
    expect(creditUsed([])).toBe(0);
  });
});

describe('dayLabel：日期标签', () => {
  it('去掉年份', () => {
    expect(dayLabel('2026-12-06')).toBe('12-06');
  });

  it('非标准输入原样返回，不抛错', () => {
    expect(dayLabel('12-06')).toBe('12-06');
    expect(dayLabel('')).toBe('');
  });
});
