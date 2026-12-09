// 订单表：共享 DataTable + 列定义；勾选状态由页面持有（导出要用）。

import { useMemo } from 'react';
import { Button, Card, Checkbox, StateBlock } from '@/components/ui';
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
  totalOrders,
  onClearFilters,
}: {
  orders: Order[];
  platforms: PlatformInfo[];
  selected: Set<string>;
  onToggle: (key: string) => void;
  onToggleAll: (checked: boolean) => void;
  page: number;
  onPage: (page: number) => void;
  /** 未筛选的订单总数：区分「库里没有」和「筛没了」 */
  totalOrders: number;
  onClearFilters?: () => void;
}) {
  const columns = useMemo(() => orderColumns(platforms), [platforms]);
  const totalPages = Math.max(1, Math.ceil(orders.length / PAGE_SIZE));
  const current = Math.min(Math.max(1, page), totalPages);
  const rows = orders.slice((current - 1) * PAGE_SIZE, current * PAGE_SIZE);
  const allSelected =
    rows.length > 0 && rows.every((order) => selected.has(ORDER_ROW_KEY(order)));

  return (
    <Card className="overflow-hidden p-0">
      <DataTable
        rows={rows}
        columns={columns}
        rowKey={ORDER_ROW_KEY}
        dense
        stickyHead
        // 列宽是硬预算：不加 table-fixed 时浏览器 auto 布局会被长商品名撑开，
        // 把实付 / 状态 / 订单号整列推出视口（1440 下只剩 3 列可见）。
        className="table-fixed"
        // 整行可点即勾选：复选框只有 14px，靠它点选一百行太细；键盘 Enter/Space 同样生效
        onRowClick={(order) => onToggle(ORDER_ROW_KEY(order))}
        rowClassName={(order) => (selected.has(ORDER_ROW_KEY(order)) ? 'bg-accent-soft/50' : '')}
        empty={
          totalOrders === 0 ? (
            <StateBlock
              kind="empty"
              title="还没有订单"
              detail="在左侧选一个平台登录，点「抓取」把订单拉回来。"
            />
          ) : (
            <StateBlock
              kind="empty"
              title="当前筛选下没有订单"
              detail="换个年份、状态或平台看看。"
              action={
                onClearFilters ? (
                  <Button size="sm" variant="soft" onClick={onClearFilters}>
                    清除筛选
                  </Button>
                ) : undefined
              }
            />
          )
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
            // 行本身也绑了勾选：这里必须挡住冒泡，否则一次点击被勾两下又弹回去
            <span onClick={(event) => event.stopPropagation()} className="inline-flex">
              <Checkbox
                type="checkbox"
                checked={selected.has(ORDER_ROW_KEY(order))}
                aria-label={`选择订单 ${order.orderId}`}
                onChange={() => onToggle(ORDER_ROW_KEY(order))}
              />
            </span>
          ),
        }}
      />
      <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs text-muted">
        <span className="tabular-nums">
          共 {orders.length} 单
          {selected.size > 0 ? ` · 已选 ${selected.size} 单` : ''}
        </span>
        <div className="flex items-center gap-1">
          <Button
            size="sm"
            variant="ghost"
            disabled={current <= 1}
            onClick={() => onPage(current - 1)}
          >
            上一页
          </Button>
          <span className="min-w-14 text-center tabular-nums text-fg2">
            {current} / {totalPages}
          </span>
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
    </Card>
  );
}
