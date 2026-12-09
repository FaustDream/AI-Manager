// 订单表的列定义：页面只回答「每列渲染什么」，表格本体走共享 DataTable。

import type { Column } from '@/components/ui/table';
import { Tag } from '@/components/ui';
import type { Order, PlatformInfo } from '@/lib/types';
import { STATE_META, STATE_TONE } from './overview-model';
import { amountOf } from './stats';
import { fmtAmount } from '@/lib/format';

function platformName(platforms: PlatformInfo[], id: string): string {
  return platforms.find((platform) => platform.id === id)?.name ?? id;
}

export function orderColumns(platforms: PlatformInfo[]): Column<Order>[] {
  return [
    {
      key: 'createdAt',
      header: '下单时间',
      width: 138,
      sortValue: (order) => order.createdAt ?? '',
      // table-fixed 下 138px 列放不下 19 位完整时间戳，秒数会被硬切；
      // 显示到分钟，完整值放 title，既不丢信息也不会把年份截掉。
      title: (order) => order.createdAt || undefined,
      cell: (order) => (
        <span className="tabular-nums text-fg2">{order.createdAt?.slice(0, 16) ?? '—'}</span>
      ),
    },
    {
      key: 'platform',
      header: '平台',
      width: 64,
      cell: (order) => <span className="text-fg2">{platformName(platforms, order.platform)}</span>,
    },
    {
      key: 'title',
      header: '商品',
      // 固定上限：长标题曾把 auto 列撑到 ~720px，把后面 6 列推出视口。
      // 280 + 其余 8 列 822 + 勾选列 36 = 1138px，1440 视口（可用约 1145px）内 9 列全可见。
      width: 280,
      truncate: true,
      title: (order) => order.title || undefined,
      cell: (order) => order.title || <span className="text-muted">—</span>,
    },
    {
      key: 'paidAmount',
      header: '实付',
      width: 88,
      align: 'right',
      sortValue: (order) => amountOf(order),
      cell: (order) =>
        order.paidAmount ? (
          <span className="font-medium tabular-nums text-fg">¥{fmtAmount(amountOf(order))}</span>
        ) : (
          <span className="text-muted">—</span>
        ),
    },
    {
      key: 'quantity',
      header: '数量',
      width: 52,
      align: 'right',
      cell: (order) => <span className="tabular-nums text-fg2">{order.quantity ?? '—'}</span>,
    },
    {
      key: 'orderState',
      header: '状态归类',
      width: 88,
      cell: (order) => (
        <Tag tone={STATE_TONE[order.orderState]} title={STATE_META[order.orderState].hint}>
          {STATE_META[order.orderState].label}
        </Tag>
      ),
    },
    {
      key: 'status',
      header: '平台状态',
      width: 104,
      truncate: true,
      title: (order) => order.status || undefined,
      cell: (order) => <span className="text-fg2">{order.status || '—'}</span>,
    },
    {
      key: 'shopName',
      header: '店铺 / 卖家',
      width: 132,
      truncate: true,
      title: (order) => order.shopName || undefined,
      cell: (order) => <span className="text-fg2">{order.shopName || '—'}</span>,
    },
    {
      key: 'orderId',
      header: '订单号',
      width: 156,
      truncate: true,
      title: (order) => order.orderId,
      cell: (order) => <span className="font-mono text-xs text-muted">{order.orderId}</span>,
    },
  ];
}
