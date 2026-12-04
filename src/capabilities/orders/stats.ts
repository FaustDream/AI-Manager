// 订单统计的纯函数：金额口径、业务线、月度趋势。
//
// 与 Reflow 的 `utils/order-stats.ts` 同一套口径，但状态归类**不再在前端重算**：
// 后端写入时已把 `orderState` 算好落库，这里直接读，避免界面、导出、统计三处
// 各判一遍平台原文。
//
// 金额口径（2026-11-08 收紧）：总计只算交易成功（success）；
// 进行中、退款（含退款中）、关闭的金额都不得计入总计。

import type { Order, OrderState } from '@/lib/types';

export type Outcome = 'paid' | 'pending' | 'refunded' | 'closed';
export type BizLine = 'shopping' | 'local';

export const ORDER_STATE_LABEL: Record<OrderState, string> = {
  success: '交易成功',
  pending: '进行中',
  refunding: '退款中',
  refunded: '已退款',
  closed: '已关闭',
};

/** `YYYY-MM-DD...` → 年月日；解析失败返回 null。 */
export function parseYmd(
  value: string | null | undefined,
): { y: number; m: number; d: number } | null {
  if (!value) return null;
  const hit = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})/.exec(value);
  if (!hit) return null;
  const y = Number(hit[1]);
  const m = Number(hit[2]);
  const d = Number(hit[3]);
  if (!y || m < 1 || m > 12 || d < 1 || d > 31) return null;
  return { y, m, d };
}

/** 实付金额 → 数字。字符串可能带 `¥`/千分位；无法解析按 0 计（0 元订单真实存在）。 */
export function amountOf(order: Order): number {
  const n = Number(String(order.paidAmount ?? '').replace(/[^\d.-]/g, ''));
  return Number.isFinite(n) ? n : 0;
}

/** 归一状态 → 四分类。状态由后端算好，前端只做映射。 */
export function outcomeOfState(state: OrderState): Outcome {
  if (state === 'success') return 'paid';
  if (state === 'pending') return 'pending';
  if (state === 'refunding' || state === 'refunded') return 'refunded';
  return 'closed';
}

export function outcomeOf(order: Order): Outcome {
  return outcomeOfState(order.orderState);
}

export interface StateMoney {
  /** 已完成交易金额：仅交易成功 */
  paid: number;
  /** 退款金额（含退款中） */
  refunded: number;
  /** 净额 = 已完成 - 退款 */
  net: number;
  paidCount: number;
  pendingCount: number;
  refundedCount: number;
  closedCount: number;
}

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

/** 按状态口径合计金额（round2 防浮点尾差）。 */
export function stateMoneyOf(orders: Order[]): StateMoney {
  let paid = 0;
  let refunded = 0;
  let paidCount = 0;
  let pendingCount = 0;
  let refundedCount = 0;
  let closedCount = 0;
  for (const order of orders) {
    const amount = amountOf(order);
    switch (order.orderState) {
      case 'success':
        paid += amount;
        paidCount += 1;
        break;
      case 'pending':
        pendingCount += 1;
        break;
      case 'refunding':
      case 'refunded':
        refunded += amount;
        refundedCount += 1;
        break;
      default:
        closedCount += 1;
    }
  }
  paid = round2(paid);
  refunded = round2(refunded);
  return {
    paid,
    refunded,
    net: round2(paid - refunded),
    paidCount,
    pendingCount,
    refundedCount,
    closedCount,
  };
}

/** 淘宝 `extra.bizType`：5000 = 本地生活（外卖/闪购），200 = 普通实物。 */
const TAOBAO_LOCAL_BIZ_TYPE = '5000';
const TB_LOCAL_TITLE_RE = /-默认$|-单点$|-到店自取$|蓝骑士|餐盒|配送费|商家配送|\d+人份/;
const TB_LOCAL_SHOP_RE = /\([^)]*店\)$/;
/** 京东外卖：没有商品页链接 + 标题是餐品。 */
const JD_LOCAL_TITLE_RE =
  /米饭|饭|粉|汤面|面条|拌面|面馆|茶|堡|饺|比萨|披萨|麻辣烫|柠檬|套餐|人份|份|肉|鸡|鸭|菜|烤|粥|饼|串|饮|卤|鲜|虾|鱼|默认|桶|杯/;

/** 业务线判定：外卖/本地生活 vs 普通购物。 */
export function bizLineOf(order: Order): BizLine {
  const bizType = order.extra?.bizType;
  if (bizType) return bizType === TAOBAO_LOCAL_BIZ_TYPE ? 'local' : 'shopping';
  if (order.extra?.bizLine) return order.extra.bizLine === 'local' ? 'local' : 'shopping';

  const title = order.title || '';
  const shop = order.shopName || '';
  if (order.platform === 'taobao') {
    return TB_LOCAL_TITLE_RE.test(title) || TB_LOCAL_SHOP_RE.test(shop) ? 'local' : 'shopping';
  }
  if (order.platform === 'jd') {
    const noProductLink = !order.extra?.itemUrl;
    return noProductLink && JD_LOCAL_TITLE_RE.test(title) ? 'local' : 'shopping';
  }
  return 'shopping';
}

/** 平台名：优先用后端给的平台清单，未知 id 原样返回。 */
export function platformNameOf(platforms: { id: string; name: string }[], id: string): string {
  return platforms.find((p) => p.id === id)?.name ?? id;
}

export interface PlatformGroup {
  id: string;
  name: string;
  orders: Order[];
}

export function groupByPlatform(
  orders: Order[],
  nameOf: (platformId: string) => string,
): PlatformGroup[] {
  const map = new Map<string, PlatformGroup>();
  for (const order of orders) {
    const group = map.get(order.platform) ?? {
      id: order.platform,
      name: nameOf(order.platform) || order.platform,
      orders: [],
    };
    group.orders.push(order);
    map.set(order.platform, group);
  }
  return [...map.values()];
}

/** 按年升序的年份列表（筛选下拉）。 */
export function yearsOf(orders: Order[]): string[] {
  const years = new Set<string>();
  for (const order of orders) {
    const ymd = parseYmd(order.createdAt);
    if (ymd) years.add(String(ymd.y));
  }
  return [...years].sort((a, b) => Number(b) - Number(a));
}

/** 筛选下拉用的状态大类（退款中并入「进行中」——钱还没退回来）。 */
export type OrderStateClass = 'success' | 'pending' | 'refunded' | 'closed';

export function orderStateClassOf(state: OrderState): OrderStateClass {
  return state === 'refunding' ? 'pending' : state;
}

/** 筛选下拉的状态选项（与后端归一状态一致）。 */
export const STATE_FILTER_OPTIONS: { value: OrderState; label: string }[] = [
  { value: 'success', label: '交易成功' },
  { value: 'pending', label: '进行中' },
  { value: 'refunding', label: '退款中' },
  { value: 'refunded', label: '已退款' },
  { value: 'closed', label: '已关闭' },
];
