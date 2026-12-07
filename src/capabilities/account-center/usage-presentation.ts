// 用量的文字口径：把所有「数怎么显示」收敛到这里，detail.tsx 只负责摆放。
//
// 契约要点：total = input + output + cache_write；input 已含缓存命中，
// cache_read 只用来算命中率，绝不叠加。token 是本地估算，界面必须标注；
// 积分走平台接口，只覆盖当前仍有余额的批次，口径见 creditUsed。

/** 无效读数统一显示占位符，不把 NaN / Infinity 漏到界面上。 */
const MISSING = '—';

/** 大 token 数按亿/万缩写（保留 1 位小数）；不足一万走千分位。 */
export function fmtToken(n: number): string {
  if (!Number.isFinite(n)) return MISSING;
  const abs = Math.abs(n);
  if (abs >= 1e8) return `${(n / 1e8).toFixed(1)} 亿`;
  if (abs >= 1e4) return `${(n / 1e4).toFixed(1)} 万`;
  return fmtCount(n);
}

/** 整数计数用千分位（3842 → '3,842'）。 */
export function fmtCount(n: number): string {
  if (!Number.isFinite(n)) return MISSING;
  return Math.round(n)
    .toString()
    .replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}

/**
 * 缓存命中率：input 为 0（或读数非法）时没有意义，返回 null 让界面显示占位符；
 * 其余情况 clamp 到 0–1，避免后端脏数据画出超过 100% 的条。
 */
export function cacheHitRate(input: number, cacheRead: number): number | null {
  if (!Number.isFinite(input) || input <= 0) return null;
  if (!Number.isFinite(cacheRead)) return null;
  return Math.min(1, Math.max(0, cacheRead / input));
}

/**
 * 平台接口口径的积分消耗：逐包 `发放(size) − 剩余(remain)`，下溢饱和到 0 再求和。
 * 与本地日志估算的 credit 完全不同的数据源；非有限或负数字段跳过，不把合计带偏。
 * 接口只返回 remain > 0 的批次，已耗尽的不在其中，所以这不是历史总消耗。
 */
export function creditUsed(packages: { size: number; remain: number }[]): number {
  return packages.reduce((sum, pkg) => {
    if (!pkg) return sum;
    const size = pkg.size;
    const remain = pkg.remain;
    // remain = 0 是合法值（整包耗尽，消耗应等于 size），只把负数当脏值。
    if (!Number.isFinite(size) || !Number.isFinite(remain) || size < 0 || remain < 0) return sum;
    return sum + Math.max(0, size - remain);
  }, 0);
}

/** 日期标签：'2026-12-06' → '12-06'，去掉年份给 30 天趋势省空间。 */
export function dayLabel(day: string): string {
  const matched = /^\d{4}-(\d{2}-\d{2})/.exec(day);
  return matched ? matched[1] : day;
}
