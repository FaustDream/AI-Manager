import { describe, expect, it } from 'vitest';
import type { Order } from '@/lib/types';
import {
  amountOf,
  bizLineOf,
  groupByPlatform,
  outcomeOf,
  parseYmd,
  stateMoneyOf,
  yearsOf,
} from './stats';

function order(partial: Partial<Order>): Order {
  return {
    platform: 'jd',
    account: '',
    orderId: '1',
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

describe('parseYmd', () => {
  it('接受横线与斜线两种分隔符', () => {
    expect(parseYmd('2026-01-02 03:04:05')).toEqual({ y: 2026, m: 1, d: 2 });
    expect(parseYmd('2026/01/02')).toEqual({ y: 2026, m: 1, d: 2 });
  });

  it('非法日期返回 null', () => {
    expect(parseYmd('')).toBeNull();
    expect(parseYmd('not-a-date')).toBeNull();
    expect(parseYmd('2026-13-01')).toBeNull();
  });
});

describe('amountOf', () => {
  it('清洗货币符号与千分位', () => {
    expect(amountOf(order({ paidAmount: '¥1,299.00' }))).toBe(1299);
    expect(amountOf(order({ paidAmount: '59.80元' }))).toBe(59.8);
  });

  it('0 元订单是合法值', () => {
    expect(amountOf(order({ paidAmount: '0.00' }))).toBe(0);
    expect(amountOf(order({ paidAmount: '' }))).toBe(0);
  });
});

describe('outcomeOf', () => {
  it('五态映射到四分类', () => {
    expect(outcomeOf(order({ orderState: 'success' }))).toBe('paid');
    expect(outcomeOf(order({ orderState: 'pending' }))).toBe('pending');
    expect(outcomeOf(order({ orderState: 'refunding' }))).toBe('refunded');
    expect(outcomeOf(order({ orderState: 'refunded' }))).toBe('refunded');
    expect(outcomeOf(order({ orderState: 'closed' }))).toBe('closed');
  });
});

describe('stateMoneyOf', () => {
  it('只有交易成功进总计；退款含退款中', () => {
    const money = stateMoneyOf([
      order({ orderId: '1', paidAmount: '100', orderState: 'success' }),
      order({ orderId: '2', paidAmount: '50', orderState: 'pending' }),
      order({ orderId: '3', paidAmount: '30', orderState: 'refunding' }),
      order({ orderId: '4', paidAmount: '20', orderState: 'refunded' }),
      order({ orderId: '5', paidAmount: '10', orderState: 'closed' }),
    ]);
    expect(money.paid).toBe(100);
    expect(money.refunded).toBe(50);
    expect(money.net).toBe(50);
    expect(money.paidCount).toBe(1);
    expect(money.pendingCount).toBe(1);
    expect(money.refundedCount).toBe(2);
    expect(money.closedCount).toBe(1);
  });
});

describe('bizLineOf', () => {
  it('淘宝 bizType 5000 是外卖', () => {
    expect(bizLineOf(order({ platform: 'taobao', extra: { bizType: '5000' } }))).toBe('local');
    expect(bizLineOf(order({ platform: 'taobao', extra: { bizType: '200' } }))).toBe('shopping');
  });

  it('京东无商品链接 + 餐品标题才是外卖', () => {
    expect(
      bizLineOf(order({ platform: 'jd', title: '黄焖鸡米饭', extra: {} })),
    ).toBe('local');
    expect(
      bizLineOf(order({ platform: 'jd', title: '黄焖鸡米饭', extra: { itemUrl: 'https://item.jd.com/1' } })),
    ).toBe('shopping');
    expect(bizLineOf(order({ platform: 'jd', title: '机械键盘', extra: {} }))).toBe('shopping');
  });
});

describe('groupByPlatform / yearsOf', () => {
  it('按平台分组并统计年份', () => {
    const groups = groupByPlatform(
      [
        order({ platform: 'jd', orderId: '1', createdAt: '2026-01-02 03:04:05' }),
        order({ platform: 'jd', orderId: '2', createdAt: '2025-01-02 03:04:05' }),
        order({ platform: 'pdd', orderId: '3', createdAt: '2026-03-02 03:04:05' }),
      ],
      (id) => (id === 'jd' ? '京东' : '拼多多'),
    );
    expect(groups).toHaveLength(2);
    expect(groups.find((g) => g.id === 'jd')?.orders).toHaveLength(2);
    expect(yearsOf(groups.flatMap((g) => g.orders))).toEqual(['2026', '2025']);
  });
});
