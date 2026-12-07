// 模型免费额度行的展示口径：纯函数，与 React 解耦，便于单测。
//
// 额度有无取决于服务端实际下发，不按模型或版本预设：真机复刻官方客户端请求头后，
// 国内/国际两版的两个模型都能拿到 quota。只有刷新真的返回 null（服务端明确未下发）
// 才提示「平台未提供额度数据」；请求失败走 runCmd 错误通道，不在这里猜原因。
import { fmtCountdown } from '@/lib/format';
import type { ModelFreeQuota } from '@/lib/types';

/**
 * 额度快照的自动刷新间隔。读的是客户端每次对话落盘的 quota，不发额外对话，
 * 所以零消耗；用户在客户端说完话后最多等这么久就能在这里看到新读数。
 * 页面切到后台时 react-query 不轮询，关掉页面也就不刷新。
 */
export const QUOTA_POLL_MS = 15_000;

/** 探测 id 与后端一致：hy4flash-free 无连字符。 */
export const HY4_PROBE_MODEL = 'hy4flash-free';
export const DEEPSEEK_PROBE_MODEL = 'deepseek-v4.1-flash';

type FreeQuotaModel = { label: string; probeModel: string };

const HY4_ROW: FreeQuotaModel = { label: 'Hy4 flash', probeModel: HY4_PROBE_MODEL };
const DEEPSEEK_ROW: FreeQuotaModel = {
  label: 'DeepSeek V4.1 Flash',
  probeModel: DEEPSEEK_PROBE_MODEL,
};

/** 国内版默认只有 Hy4；国内版账号不显示 DeepSeek，也不为它发探测请求。 */
export const FREE_QUOTA_MODELS: ReadonlyArray<FreeQuotaModel> = [HY4_ROW];

/**
 * 按版本给出免费额度行：国际版多一行 DeepSeek，与后端按版本下发的额度行一致。
 */
export function freeQuotaModels(intl: boolean): ReadonlyArray<FreeQuotaModel> {
  return intl ? [HY4_ROW, DEEPSEEK_ROW] : FREE_QUOTA_MODELS;
}

/** SSE 用两版模型并集按 label 查：国际版 DeepSeek 的推送才不会丢读数。 */
const ALL_FREE_QUOTA_MODELS: ReadonlyArray<FreeQuotaModel> = [HY4_ROW, DEEPSEEK_ROW];

/**
 * SSE 推送按 iid 分组，界面按 `iid|模型` 索引，这里做一次转换。
 * 用 label 而不是 model 对齐：后端 model 口径有 hy4flash-free / hy4-flash-free /
 * hy4-flash 多种写法，而 label 始终收敛到两版模型的两类，不会因换口径漏读。
 */
export function quotaPayloadToLiveMap(
  payload: Record<string, ModelFreeQuota[]>,
): Record<string, ModelFreeQuota> {
  const out: Record<string, ModelFreeQuota> = {};
  for (const [iid, rows] of Object.entries(payload)) {
    if (!Array.isArray(rows)) continue;
    for (const quota of rows) {
      const probe = ALL_FREE_QUOTA_MODELS.find((m) => m.label === quota?.label)?.probeModel;
      if (!probe) continue;
      out[`${iid}|${probe}`] = quota;
    }
  }
  return out;
}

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
    // 429 用完也要告诉用户什么时候恢复；只有服务端没带 resetAt 时才只剩「已用完」。
    if (free.exhausted) {
      const tail =
        free.resets_at !== null
          ? `（已用完 · ${fmtCountdown(free.resets_at, now)}）`
          : '（已用完）';
      return `剩余 ${left.toFixed(0)}%${tail}`;
    }
    return `剩余 ${left.toFixed(0)}% · ${fmtCountdown(free.resets_at, now)}`;
  }
  return '点刷新获取实时额度';
}

/** 明确说平台未提供，不再让用户反复点一个真正拿不到数的按钮。 */
export const QUOTA_NO_SOURCE_TOAST = '该模型平台未提供额度数据';
