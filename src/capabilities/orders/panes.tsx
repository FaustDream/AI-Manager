// 三个视图：总览（钱花在哪）、趋势（时间走势）、对比（平台结构）。
//
// 图表只负责画，筛选联动由页面传入回调；表格一律走共享 DataTable。

import { Card } from '@/components/ui';
import { DataTable, type Column } from '@/components/ui/table';
import type { OrderState } from '@/lib/types';
import { Gauge, MatrixTable, MonthlyBars, PlatformBars, STATE_COLOR, StateStrip, TrendLine, money, percent } from './charts';
import type { Breakdown, MonthPoint, PlatformStateRow } from './overview-model';
import { STATE_META } from './overview-model';

function Kpi({ label, value, sub }: { label: string; value: string; sub?: string }) {
  return (
    <Card className="p-3">
      <div className="text-xs text-muted">{label}</div>
      <div className="mt-1 text-xl font-semibold tabular-nums text-fg">{value}</div>
      {sub ? <div className="mt-0.5 text-xs text-muted">{sub}</div> : null}
    </Card>
  );
}

export function OverviewPane({
  breakdown,
  monthly,
  matrix,
  onState,
  onMonth,
}: {
  breakdown: Breakdown;
  monthly: MonthPoint[];
  matrix: PlatformStateRow[];
  onState: (state: OrderState) => void;
  onMonth: (monthKey: string) => void;
}) {
  return (
    <div className="flex flex-col gap-3">
      <div className="grid grid-cols-2 gap-2 lg:grid-cols-4">
        <Kpi label="订单总数" value={String(breakdown.count)} sub={`${matrix.length} 个平台`} />
        <Kpi label="交易成功" value={money(breakdown.paidAmount)} sub={`${breakdown.paidCount} 单`} />
        <Kpi label="在途金额" value={money(breakdown.inFlightAmount)} sub="进行中 + 退款中" />
        <Kpi label="净支出" value={money(breakdown.netSpend)} sub={`已退款 ${money(breakdown.refundedAmount)}`} />
      </div>

      <Card className="p-4">
        <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
          <span className="text-sm font-medium text-fg">状态金额分布</span>
          <span className="text-xs text-muted">占比分母 = 全部订单金额</span>
        </div>
        <StateStrip slices={breakdown.slices} onSelect={onState} />
        <div className="mt-3 grid grid-cols-2 gap-2 md:grid-cols-5">
          {breakdown.slices.map((slice) => (
            <button
              key={slice.key}
              type="button"
              className="cursor-pointer rounded-lg border border-line px-2.5 py-2 text-left transition-colors hover:bg-hover"
              onClick={() => onState(slice.key)}
              title={slice.meta.hint}
            >
              <span className="flex items-center gap-1.5 text-xs text-muted">
                <span
                  aria-hidden
                  className="h-2 w-2 rounded-full"
                  style={{ background: STATE_COLOR[slice.key] }}
                />
                {slice.meta.label}
              </span>
              <span className="mt-1 block text-sm font-semibold tabular-nums text-fg">
                {money(slice.amount)}
              </span>
              <span className="block text-xs text-muted">
                {slice.count} 单 · {percent(slice.amountShare)}
              </span>
            </button>
          ))}
        </div>
      </Card>

      <div className="grid gap-3 lg:grid-cols-[1fr_280px]">
        <Card className="p-4">
          <div className="mb-1 flex items-baseline justify-between gap-2">
            <span className="text-sm font-medium text-fg">近 12 个月</span>
            <span className="text-xs text-muted">点柱子按月筛选</span>
          </div>
          <MonthlyBars points={monthly} onSelect={onMonth} />
        </Card>
        <Card className="flex flex-col items-center justify-center p-4">
          <Gauge rate={breakdown.refundRate} />
          <p className="mt-2 text-center text-xs text-muted">
            退款率 =（退款中 + 已退款）/（成功 + 退款中 + 已退款）
          </p>
        </Card>
      </div>

      <Card className="p-4">
        <div className="mb-2 text-sm font-medium text-fg">平台 × 状态</div>
        <MatrixTable rows={matrix} />
      </Card>
    </div>
  );
}

export function TrendsPane({ monthly }: { monthly: MonthPoint[] }) {
  const columns: Column<MonthPoint>[] = [
    { key: 'label', header: '月份', width: 80, cell: (point) => point.key },
    {
      key: 'paid',
      header: '成功',
      width: 110,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-ok">{money(point.paidAmount)}</span>,
    },
    {
      key: 'refund',
      header: '退款',
      width: 110,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-bad">{money(point.refundAmount)}</span>,
    },
    {
      key: 'pending',
      header: '进行中',
      width: 110,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-info">{money(point.pendingAmount)}</span>,
    },
    {
      key: 'closed',
      header: '已关闭',
      width: 110,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-muted">{money(point.closedAmount)}</span>,
    },
    {
      key: 'count',
      header: '单数',
      width: 70,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-fg2">{point.count}</span>,
    },
  ];
  return (
    <div className="flex flex-col gap-3">
      <Card className="p-4">
        <div className="mb-1 flex flex-wrap items-baseline gap-3">
          <span className="text-sm font-medium text-fg">近 12 个月趋势</span>
          <span className="text-xs text-muted">成功金额（实线） / 退款金额（虚线）</span>
        </div>
        <TrendLine points={monthly} />
      </Card>
      <Card className="p-4">
        <DataTable
          rows={[...monthly].reverse()}
          columns={columns}
          rowKey={(point) => point.key}
          dense
          empty="当前筛选下没有订单"
        />
      </Card>
    </div>
  );
}

export function ComparePane({ matrix }: { matrix: PlatformStateRow[] }) {
  return (
    <div className="flex flex-col gap-3">
      <Card className="p-4">
        <div className="mb-3 flex items-baseline justify-between gap-2">
          <span className="text-sm font-medium text-fg">平台金额结构</span>
          <span className="text-xs text-muted">按金额降序；分段颜色 = 状态</span>
        </div>
        {matrix.length ? (
          <PlatformBars rows={matrix} />
        ) : (
          <p className="py-6 text-center text-xs text-muted">当前筛选下没有订单</p>
        )}
      </Card>
      <div className="grid gap-2 md:grid-cols-2 xl:grid-cols-4">
        {matrix.map((row) => (
          <Card key={row.id} className="p-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-medium text-fg">{row.label}</span>
              <span className="text-xs text-muted">{row.count} 单</span>
            </div>
            <div className="mt-2 text-lg font-semibold tabular-nums text-fg">{money(row.amount)}</div>
            <div className="mt-1 text-xs text-muted">
              成功 {money(row.amounts[0])} · 退款 {money(row.amounts[2] + row.amounts[3])}
            </div>
          </Card>
        ))}
      </div>
    </div>
  );
}

/** 五态图例（只在需要解释颜色的地方出现，页面不铺名词解释）。 */
export function StateLegend() {
  return (
    <div className="flex flex-wrap items-center gap-3 text-xs text-muted">
      {Object.values(STATE_META).map((meta) => (
        <span key={meta.key} className="flex items-center gap-1.5">
          <span aria-hidden className="h-2 w-2 rounded-full" style={{ background: STATE_COLOR[meta.key] }} />
          {meta.label}
        </span>
      ))}
    </div>
  );
}
