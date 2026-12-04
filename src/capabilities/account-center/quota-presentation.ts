// 模型免费额度行的展示口径：纯函数，与 React 解耦，便于单测。
//
// 额度有无取决于服务端实际下发，不按模型或版本预设：真机复刻官方客户端请求头后，
// 国内/国际两版的两个模型都能拿到 quota。只有刷新真的返回 null（服务端明确未下发）
// 才提示「平台未提供额度数据」；请求失败走 runCmd 错误通道，不在这里猜原因。
import { fmtCountdown } from '@/lib/format';
import type { ModelFreeQuota } from '@/lib/types';

/** 探测 id 与后端一致：hy4flash-free 无连字符。 */
export const HY4_PROBE_MODEL = 'hy4flash-free';
export const DEEPSEEK_PROBE_MODEL = 'deepseek-v4.1-flash';

/** 展示行：label 与后端下发的 label 对齐，probeModel 用于发刷新命令。 */
export const FREE_QUOTA_MODELS: ReadonlyArray<{ label: string; probeModel: string }> = [
  { label: 'Hy4 flash', probeModel: HY4_PROBE_MODEL },
  { label: 'DeepSeek V4.1 Flash', probeModel: DEEPSEEK_PROBE_MODEL },
];

/**
 * 服务端 percent 是「已用」百分比，界面显示剩余，所以用 100 减它。
 * 已用完（服务端 429）优先于过期判断：即使 resets_at 已过也保持 0%，不能回涨。
 * 过期且未标 exhausted 的快照属于上一周期，按无读数处理。
 */
export function quotaLeft(free: ModelFreeQuota | null | undefined, now: number): number | null {
  if (!free) return null;
  const stale = !!free.resets_at && free.resets_at <= now;
  if (!free.exhausted && stale) return null;
  return Math.max(0, Math.min(100, 100 - free.percent));
}

/** 行右侧文案：有读数显示剩余与重置；无读数一律提示刷新，不预设任何模型「平台未提供」。 */
export function quotaStatusText(args: {
  free: ModelFreeQuota | null | undefined;
  left: number | null;
  now: number;
}): string {
  const { free, left, now } = args;
  if (free && left !== null) {
    const tail = free.exhausted ? '（已用完）' : ` · ${fmtCountdown(free.resets_at, now)}`;
    return `剩余 ${left.toFixed(0)}%${tail}`;
  }
  return '点刷新获取实时额度';
}

/**
 * 刷新返回三态：有值写读数；null 是服务端明确无数据；undefined 是 runCmd 已 toast
 * 过的失败（后端 message 在既有错误通道里），这里不能再补一句含糊提示。
 */
export type QuotaRefreshOutcome =
  | { kind: 'ok'; quota: ModelFreeQuota }
  | { kind: 'no-source' }
  | { kind: 'failed' };

export function classifyQuotaRefresh(
  out: ModelFreeQuota | null | undefined,
): QuotaRefreshOutcome {
  if (out === undefined) return { kind: 'failed' };
  if (out === null) return { kind: 'no-source' };
  return { kind: 'ok', quota: out };
}

/** 明确说平台未提供，不再让用户反复点一个真正拿不到数的按钮。 */
export const QUOTA_NO_SOURCE_TOAST = '该模型平台未提供额度数据';
