// 订单表：共享 DataTable + 列定义；勾选状态由页面持有（导出要用）。

import { useMemo } from 'react';
import { Button, Checkbox } from '@/components/ui';
import { DataTable } from '@/components/ui/table';
import type { Order, PlatformInfo } from '@/lib/types';
import { orderColumns } from './columns';

export const ORDER_ROW_KEY = (order: Order): string =>
  `${order.platform}|${order.account}|${order.orderId}`;

const PAGE_SIZE = 100;

export function OrdersTable({
  orders,
  platforms,
  selected,
  onToggle,
  onToggleAll,
  page,
  onPage,
}: {
  orders: Order[];
  platforms: PlatformInfo[];
  selected: Set<string>;
  onToggle: (key: string) => void;
  onToggleAll: (checked: boolean) => void;
  page: number;
  onPage: (page: number) => void;
}) {
  const columns = useMemo(() => orderColumns(platforms), [platforms]);
  const totalPages = Math.max(1, Math.ceil(orders.length / PAGE_SIZE));
  const current = Math.min(Math.max(1, page), totalPages);
  const rows = orders.slice((current - 1) * PAGE_SIZE, current * PAGE_SIZE);
  const allSelected =
    rows.length > 0 && rows.every((order) => selected.has(ORDER_ROW_KEY(order)));

  return (
    <div className="flex min-h-0 flex-col gap-2">
      <DataTable
        rows={rows}
        columns={columns}
        rowKey={ORDER_ROW_KEY}
        dense
        stickyHead
        empty={
          <span className="text-muted">
            还没有订单。先在左侧选择平台并登录，再点「抓取」。
          </span>
        }
        lead={{
          width: 36,
          head: (
            <Checkbox
              type="checkbox"
              checked={allSelected}
              aria-label="全选本页订单"
              onChange={(event) => onToggleAll(event.target.checked)}
            />
          ),
          cell: (order) => (
            <Checkbox
              type="checkbox"
              checked={selected.has(ORDER_ROW_KEY(order))}
              aria-label={`选择订单 ${order.orderId}`}
              onChange={() => onToggle(ORDER_ROW_KEY(order))}
            />
          ),
        }}
      />
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted">
        <span>
          共 {orders.length} 单 · 第 {current}/{totalPages} 页
          {selected.size > 0 ? ` · 已选 ${selected.size} 单` : ''}
        </span>
        <div className="flex items-center gap-1.5">
          <Button
            size="sm"
            variant="ghost"
            disabled={current <= 1}
            onClick={() => onPage(current - 1)}
          >
            上一页
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={current >= totalPages}
            onClick={() => onPage(current + 1)}
          >
            下一页
          </Button>
        </div>
      </div>
    </div>
  );
}
