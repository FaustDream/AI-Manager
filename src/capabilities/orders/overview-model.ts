// 数据总览模型：五态金额分布、月度序列、平台 × 状态矩阵。
//
// 移植自 Reflow 的 `utils/overview-model.ts`，保留三个关键取舍：
// 1. 状态是主角：五态各自给金额/单数/占比，一条堆叠带说清「钱卡在哪」；
// 2. 占比分母是「全部订单金额」，不是成功金额，否则各态加起来不到 100%；
// 3. 筛选分层：时间/业务线/平台决定状态分布与矩阵；状态/月份只影响明细。
//
// 纯函数，不依赖 React；状态直接读后端落库的 `orderState`。

import type { Order, OrderState } from '@/lib/types';
import { amountOf, bizLineOf, parseYmd, type BizLine } from './stats';

export interface StateMeta {
  key: OrderState;
  label: string;
  short: string;
  /** 主色（项目令牌）：跟随主题 */
  color: string;
  /** 同色系浅底 */
  soft: string;
  hint: string;
}

/** 展示顺序 = 用户关心的顺序：钱花成了 → 还在路上 → 正在退 → 已退回 → 没成交。 */
export const STATE_ORDER: OrderState[] = [
  'success',
  'pending',
  'refunding',
  'refunded',
  'closed',
];

export const STATE_META: Record<OrderState, StateMeta> = {
  success: {
    key: 'success',
    label: '交易成功',
    short: '成功',
    color: 'text-ok',
    soft: 'bg-ok/10',
    hint: '已完成、钱确实花掉的订单',
  },
  pending: {
    key: 'pending',
    label: '进行中',
    short: '进行中',
    color: 'text-info',
    soft: 'bg-info/10',
    hint: '待付款 / 待发货 / 运输中，交易尚未完成',
  },
  refunding: {
    key: 'refunding',
    label: '退款中',
    short: '退款中',
    color: 'text-warn',
    soft: 'bg-warn/10',
    hint: '退款已发起、钱还没回到账上',
  },
  refunded: {
    key: 'refunded',
    label: '已退款',
    short: '已退款',
    color: 'text-bad',
    soft: 'bg-bad/10',
    hint: '钱已退回，订单未成交',
  },
  closed: {
    key: 'closed',
    label: '已关闭',
    short: '已关闭',
    color: 'text-muted',
    soft: 'bg-sunken',
    hint: '取消 / 超时未付款等未成交订单',
  },
};

/** 与 `Tag` 的 tone 对齐（表格里用状态标签，不用自绘色块）。 */
export const STATE_TONE: Record<OrderState, 'ok' | 'info' | 'warn' | 'bad' | 'muted'> = {
  success: 'ok',
  pending: 'info',
  refunding: 'warn',
  refunded: 'bad',
  closed: 'muted',
};

export type TimeRange = 'all' | 'year' | '90d' | '30d' | '7d';
export type BizScope = 'all' | BizLine;

export interface OverviewFilter {
  range: TimeRange;
  biz: BizScope;
  /** 平台 id 白名单（空 = 不限） */
  platforms: string[];
  /** 归一状态（空 = 不限） */
  states: OrderState[];
  /** 锁定月份 `YYYY-MM`（点月度柱进入），null = 不限 */
  month: string | null;
}

export function emptyFilter(): OverviewFilter {
  return { range: 'all', biz: 'all', platforms: [], states: [], month: null };
}

const DAY_MS = 86_400_000;

/** `YYYY-MM` 月键 */
export function monthKeyOf(order: Order): string | null {
  const ymd = parseYmd(order.createdAt);
  return ymd ? `${ymd.y}-${String(ymd.m).padStart(2, '0')}` : null;
}

/** 单条订单是否落在筛选内。`now` 注入以便测试。 */
export function matchOrder(
  order: Order,
  filter: OverviewFilter,
  now: Date = new Date(),
): boolean {
  if (filter.biz !== 'all' && bizLineOf(order) !== filter.biz) return false;
  if (filter.platforms.length && !filter.platforms.includes(order.platform)) return false;
  if (filter.states.length && !filter.states.includes(order.orderState)) return false;

  if (filter.range !== 'all') {
    const ymd = parseYmd(order.createdAt);
    // 无下单时间：无法判断落在哪个区间，一律不算命中（宁可少算，不要算错区间）
    if (!ymd) return false;
    const t = new Date(ymd.y, ymd.m - 1, ymd.d).getTime();
    if (filter.range === 'year') {
      if (ymd.y !== now.getFullYear()) return false;
    } else {
      const days = filter.range === '7d' ? 7 : filter.range === '30d' ? 30 : 90;
      if (t < now.getTime() - days * DAY_MS) return false;
    }
  }

  if (filter.month && monthKeyOf(order) !== filter.month) return false;
  return true;
}

export function filterOverviewOrders(
  orders: Order[],
  filter: OverviewFilter,
  now: Date = new Date(),
): Order[] {
  return orders.filter((order) => matchOrder(order, filter, now));
}

export interface StateSlice {
  key: OrderState;
  meta: StateMeta;
  count: number;
  amount: number;
  /** 金额占「全部订单金额」的比例 0–1 */
  amountShare: number;
  /** 单量占比 0–1 */
  countShare: number;
  /** 该状态的平均单笔 */
  avg: number;
}

export interface Breakdown {
  slices: StateSlice[];
  count: number;
  /** 全部订单金额（五态金额之和 = 占比分母） */
  amount: number;
  /** 交易成功金额（唯一「钱真的花掉了」的口径） */
  paidAmount: number;
  paidCount: number;
  /** 在途金额：进行中 + 退款中 */
  inFlightAmount: number;
  /** 已退款金额（含退款中） */
  refundedAmount: number;
  /** 净支出 = 成功 - 已退款 */
  netSpend: number;
  /** 退款率 =（退款中 + 已退款）/（成功 + 退款中 + 已退款） */
  refundRate: number;
}

function round2(n: number): number {
  return Math.round(n * 100) / 100;
}

/** 五态金额/单量分布 + 派生指标。 */
export function buildBreakdown(orders: Order[]): Breakdown {
  const acc = new Map<OrderState, { count: number; amount: number }>();
  for (const key of STATE_ORDER) acc.set(key, { count: 0, amount: 0 });

  for (const order of orders) {
    const bucket = acc.get(order.orderState);
    if (!bucket) continue;
    bucket.count += 1;
    bucket.amount += amountOf(order);
  }

  let count = 0;
  let amount = 0;
  for (const value of acc.values()) {
    count += value.count;
    amount += value.amount;
  }

  const slices = STATE_ORDER.map<StateSlice>((key) => {
    const value = acc.get(key) ?? { count: 0, amount: 0 };
    return {
      key,
      meta: STATE_META[key],
      count: value.count,
      amount: round2(value.amount),
      amountShare: amount > 0 ? value.amount / amount : 0,
      countShare: count > 0 ? value.count / count : 0,
      avg: value.count > 0 ? round2(value.amount / value.count) : 0,
    };
  });

  const at = (key: OrderState): StateSlice =>
    slices.find((slice) => slice.key === key) as StateSlice;
  const paidAmount = at('success').amount;
  const refundedAmount = round2(at('refunding').amount + at('refunded').amount);
  const inFlightAmount = round2(at('pending').amount + at('refunding').amount);
  const denom = paidAmount + refundedAmount;

  return {
    slices,
    count,
    amount: round2(amount),
    paidAmount,
    paidCount: at('success').count,
    inFlightAmount,
    refundedAmount,
    netSpend: round2(paidAmount - refundedAmount),
    refundRate: denom > 0 ? refundedAmount / denom : 0,
  };
}

export interface MonthPoint {
  /** `YYYY-MM` */
  key: string;
  /** 横轴标签：`3月` */
  label: string;
  count: number;
  paidCount: number;
  paidAmount: number;
  refundCount: number;
  refundAmount: number;
  pendingAmount: number;
  closedAmount: number;
}

/** 近 N 个月按月聚合（跨年，空月补零保证横轴连续）。 */
export function buildMonthlySeries(
  orders: Order[],
  monthsCount: number,
  now: Date = new Date(),
): MonthPoint[] {
  const n = Math.max(1, Math.floor(monthsCount));
  const start = new Date(now.getFullYear(), now.getMonth() - (n - 1), 1);
  const buckets = new Map<string, MonthPoint>();

  for (let i = 0; i < n; i++) {
    const date = new Date(start.getFullYear(), start.getMonth() + i, 1);
    const key = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}`;
    buckets.set(key, {
      key,
      label: `${date.getMonth() + 1}月`,
      count: 0,
      paidCount: 0,
      paidAmount: 0,
      refundCount: 0,
      refundAmount: 0,
      pendingAmount: 0,
      closedAmount: 0,
    });
  }

  for (const order of orders) {
    const key = monthKeyOf(order);
    if (!key) continue;
    const bucket = buckets.get(key);
    if (!bucket) continue;
    const amount = amountOf(order);
    bucket.count += 1;
    switch (order.orderState) {
      case 'success':
        bucket.paidCount += 1;
        bucket.paidAmount += amount;
        break;
      case 'refunding':
      case 'refunded':
        bucket.refundCount += 1;
        bucket.refundAmount += amount;
        break;
      case 'pending':
        bucket.pendingAmount += amount;
        break;
      default:
        bucket.closedAmount += amount;
    }
  }

  return [...buckets.values()].map((bucket) => ({
    ...bucket,
    paidAmount: round2(bucket.paidAmount),
    refundAmount: round2(bucket.refundAmount),
    pendingAmount: round2(bucket.pendingAmount),
    closedAmount: round2(bucket.closedAmount),
  }));
}

export interface PlatformStateRow {
  id: string;
  label: string;
  count: number;
  amount: number;
  /** 该平台金额占全部平台金额的比例 0–1 */
  share: number;
  byState: Record<OrderState, number>;
  /** 每个状态的金额，顺序与 STATE_ORDER 一致 */
  amounts: number[];
}

/** 平台 × 状态金额矩阵，按金额降序。 */
export function buildPlatformMatrix(
  orders: Order[],
  nameOf: (platformId: string) => string,
): PlatformStateRow[] {
  const map = new Map<string, PlatformStateRow>();
  let total = 0;

  for (const order of orders) {
    const amount = amountOf(order);
    total += amount;
    let row = map.get(order.platform);
    if (!row) {
      row = {
        id: order.platform,
        label: nameOf(order.platform) || order.platform,
        count: 0,
        amount: 0,
        share: 0,
        byState: { success: 0, pending: 0, refunding: 0, refunded: 0, closed: 0 },
        amounts: STATE_ORDER.map(() => 0),
      };
      map.set(order.platform, row);
    }
    row.count += 1;
    row.amount += amount;
    row.byState[order.orderState] += 1;
    row.amounts[STATE_ORDER.indexOf(order.orderState)] += amount;
  }

  return [...map.values()]
    .map((row) => ({
      ...row,
      amount: round2(row.amount),
      amounts: row.amounts.map(round2),
      share: total > 0 ? row.amount / total : 0,
    }))
    .sort((a, b) => b.amount - a.amount || b.count - a.count);
}

/**
 * 净额方向：正数 = 花出去（净支出），负数 = 退回来（净退回）。
 * 展示层用正数金额 + 方向标签，而不是「¥-123」这种读不通的写法。
 */
export function netFlowOf(netSpend: number): { label: string; amount: number } {
  return netSpend < 0
    ? { label: '净退回', amount: -netSpend }
    : { label: '净支出', amount: netSpend };
}

/**
 * 轴刻度：把最大值抬到「整齐」的档位（1/1.2/1.5/2/2.5/3/4/5/6/8/10 × 10ⁿ）。
 * 四等分不一定落在整数上（如 5 → 1.25 / 2.5 / 3.75），所以刻度文字要按实际值显示，
 * 不能四舍五入——否则标签会离开它对应的网格线。
 */
export function niceMax(value: number): number {
  if (!Number.isFinite(value) || value <= 0) return 1;
  const magnitude = 10 ** Math.floor(Math.log10(value));
  for (const step of [1, 1.2, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10]) {
    if (magnitude * step >= value) return magnitude * step;
  }
  return magnitude * 10;
}

/** 刻度文字：整轴统一单位（过万才换「万」），不在一根轴上混两种量级。 */
export function tickText(value: number, max: number): string {
  if (value === 0) return '0';
  if (max >= 10000) return `${Number((value / 10000).toFixed(2))}万`;
  // 小额保留两位小数，避免 max=1 时四等分成 0/0/1/1/1；大额走千分位
  if (max < 10) return String(Number(value.toFixed(2)));
  return Math.round(value).toLocaleString('en-US');
}

/** 有下单记录的天数。 */
export function activeDaysOf(orders: Order[]): number {
  const days = new Set<string>();
  for (const order of orders) {
    const ymd = parseYmd(order.createdAt);
    if (ymd) days.add(`${ymd.y}-${ymd.m}-${ymd.d}`);
  }
  return days.size;
}

/** 最早 / 最晚下单单据的日期（`YYYY-MM-DD`，无数据返回空串）。 */
export function dateRangeOf(orders: Order[]): { first: string; last: string } {
  let first = '';
  let last = '';
  for (const order of orders) {
    const ymd = parseYmd(order.createdAt);
    if (!ymd) continue;
    const date = `${ymd.y}-${String(ymd.m).padStart(2, '0')}-${String(ymd.d).padStart(2, '0')}`;
    if (!first || date < first) first = date;
    if (!last || date > last) last = date;
  }
  return { first, last };
}
