import { describe, expect, it } from 'vitest';
import type { Order } from '@/lib/types';
import {
  buildBreakdown,
  buildMonthlySeries,
  buildPlatformMatrix,
  emptyFilter,
  filterOverviewOrders,
  matchOrder,
  netFlowOf,
  niceMax,
  STATE_ORDER,
  tickText,
} from './overview-model';

function order(partial: Partial<Order>): Order {
  return {
    platform: 'jd',
    account: '',
    orderId: Math.random().toString(36).slice(2),
    createdAt: '2026-01-02 03:04:05',
    title: '商品',
    imageUrl: '',
    unitPrice: '',
    paidAmount: '10.00',
    quantity: 1,
    status: '交易成功',
    orderState: 'success',
    shopName: '',
    receiverName: '',
    receiverAddress: '',
    receiverPhone: '',
    logisticsCompany: '',
    trackingNo: '',
    paidAt: null,
    shippedAt: null,
    completedAt: null,
    extra: {},
    ...partial,
  };
}

describe('buildBreakdown', () => {
  it('占比分母是全部订单金额，不是成功金额', () => {
    const breakdown = buildBreakdown([
      order({ paidAmount: '100', orderState: 'success' }),
      order({ paidAmount: '50', orderState: 'pending' }),
      order({ paidAmount: '30', orderState: 'refunding' }),
      order({ paidAmount: '20', orderState: 'refunded' }),
      order({ paidAmount: '10', orderState: 'closed' }),
    ]);
    expect(breakdown.amount).toBe(210);
    expect(breakdown.paidAmount).toBe(100);
    expect(breakdown.refundedAmount).toBe(50);
    expect(breakdown.inFlightAmount).toBe(80);
    expect(breakdown.netSpend).toBe(50);
    // 退款率 =（退款中 + 已退款）/（成功 + 退款中 + 已退款）
    expect(breakdown.refundRate).toBeCloseTo(50 / 150, 5);
    const success = breakdown.slices.find((s) => s.key === 'success');
    expect(success?.amountShare).toBeCloseTo(100 / 210, 5);
  });

  it('空数据不产生 NaN', () => {
    const breakdown = buildBreakdown([]);
    expect(breakdown.count).toBe(0);
    expect(breakdown.amount).toBe(0);
    expect(breakdown.refundRate).toBe(0);
    expect(breakdown.slices.every((s) => s.amountShare === 0)).toBe(true);
  });

  it('五态顺序固定', () => {
    const breakdown = buildBreakdown([]);
    expect(breakdown.slices.map((s) => s.key)).toEqual(STATE_ORDER);
  });
});

describe('buildMonthlySeries', () => {
  it('空月补零且窗口外不统计', () => {
    const now = new Date(2026, 2, 15);
    const series = buildMonthlySeries(
      [
        order({ createdAt: '2026-03-02 03:04:05', paidAmount: '10', orderState: 'success' }),
        order({ createdAt: '2026-01-02 03:04:05', paidAmount: '20', orderState: 'success' }),
        order({ createdAt: '2025-12-02 03:04:05', paidAmount: '30', orderState: 'success' }),
      ],
      3,
      now,
    );
    expect(series.map((p) => p.key)).toEqual(['2026-01', '2026-02', '2026-03']);
    expect(series[0].paidAmount).toBe(20);
    expect(series[1].paidAmount).toBe(0);
    expect(series[2].paidAmount).toBe(10);
  });

  it('退款计入 refundAmount，进行中单列', () => {
    const series = buildMonthlySeries(
      [
        order({ createdAt: '2026-03-02 03:04:05', paidAmount: '10', orderState: 'refunding' }),
        order({ createdAt: '2026-03-03 03:04:05', paidAmount: '20', orderState: 'pending' }),
      ],
      1,
      new Date(2026, 2, 15),
    );
    expect(series[0].refundAmount).toBe(10);
    expect(series[0].pendingAmount).toBe(20);
    expect(series[0].paidAmount).toBe(0);
  });
});

describe('buildPlatformMatrix', () => {
  it('按金额降序，状态金额与顺序一致', () => {
    const rows = buildPlatformMatrix(
      [
        order({ platform: 'jd', paidAmount: '100', orderState: 'success' }),
        order({ platform: 'jd', paidAmount: '50', orderState: 'refunded' }),
        order({ platform: 'pdd', paidAmount: '30', orderState: 'success' }),
      ],
      (id) => (id === 'jd' ? '京东' : '拼多多'),
    );
    expect(rows[0].id).toBe('jd');
    expect(rows[0].amount).toBe(150);
    expect(rows[0].byState.success).toBe(1);
    expect(rows[0].byState.refunded).toBe(1);
    expect(rows[0].amounts[0]).toBe(100);
    expect(rows[0].amounts[3]).toBe(50);
    expect(rows[1].share).toBeCloseTo(30 / 180, 5);
  });
});

describe('matchOrder', () => {
  const now = new Date(2026, 2, 15);

  it('按状态与平台过滤', () => {
    const filter = { ...emptyFilter(), states: ['success' as const], platforms: ['jd'] };
    expect(matchOrder(order({ platform: 'jd', orderState: 'success' }), filter, now)).toBe(true);
    expect(matchOrder(order({ platform: 'pdd', orderState: 'success' }), filter, now)).toBe(false);
    expect(matchOrder(order({ platform: 'jd', orderState: 'pending' }), filter, now)).toBe(false);
  });

  it('按月份锁定', () => {
    const filter = { ...emptyFilter(), month: '2026-03' };
    expect(matchOrder(order({ createdAt: '2026-03-02 03:04:05' }), filter, now)).toBe(true);
    expect(matchOrder(order({ createdAt: '2026-02-02 03:04:05' }), filter, now)).toBe(false);
  });

  it('近 N 天与今年', () => {
    const recent = order({ createdAt: '2026-03-14 03:04:05' });
    const old = order({ createdAt: '2025-03-14 03:04:05' });
    expect(matchOrder(recent, { ...emptyFilter(), range: '7d' }, now)).toBe(true);
    expect(matchOrder(old, { ...emptyFilter(), range: '7d' }, now)).toBe(false);
    expect(matchOrder(old, { ...emptyFilter(), range: 'year' }, now)).toBe(false);
  });

  it('无下单时间不落任何时间区间', () => {
    expect(
      matchOrder(order({ createdAt: null }), { ...emptyFilter(), range: '30d' }, now),
    ).toBe(false);
  });

  it('filterOverviewOrders 与 matchOrder 一致', () => {
    const orders = [
      order({ orderId: '1', orderState: 'success' }),
      order({ orderId: '2', orderState: 'closed' }),
    ];
    const filtered = filterOverviewOrders(orders, { ...emptyFilter(), states: ['success'] }, now);
    expect(filtered.map((o) => o.orderId)).toEqual(['1']);
  });
});


// 展示口径的纯函数：刻度必须贴着网格线，净额方向不能显示成负数金额。
describe('netFlowOf', () => {
  it('正数显示净支出', () => {
    expect(netFlowOf(50)).toEqual({ label: '净支出', amount: 50 });
  });

  it('负数显示净退回并取绝对值', () => {
    expect(netFlowOf(-30)).toEqual({ label: '净退回', amount: 30 });
  });

  it('零仍是净支出', () => {
    expect(netFlowOf(0)).toEqual({ label: '净支出', amount: 0 });
  });
});

describe('niceMax / tickText', () => {
  it('四等分刻度与网格线位置一致（不四舍五入成整数）', () => {
    const max = niceMax(4.6);
    expect(max).toBe(5);
    expect([0, 0.25, 0.5, 0.75, 1].map((r) => tickText(max * r, max))).toEqual([
      '0', '1.25', '2.5', '3.75', '5',
    ]);
  });

  it('大额刻度保留千分位', () => {
    const max = niceMax(4557.64);
    expect(max).toBe(5000);
    expect(tickText(1250, max)).toBe('1,250');
    expect(tickText(max, max)).toBe('5,000');
  });

  it('过万刻度统一用万，不在一根轴上混单位', () => {
    const max = niceMax(76000);
    expect(max).toBe(80000);
    expect(tickText(20000, max)).toBe('2万');
  });

  it('极小值不产生重复标签', () => {
    const max = niceMax(0.5);
    expect([0, 0.25, 0.5, 0.75, 1].map((r) => tickText(max * r, max))).toEqual([
      '0', '0.13', '0.25', '0.38', '0.5',
    ]);
  });
});
