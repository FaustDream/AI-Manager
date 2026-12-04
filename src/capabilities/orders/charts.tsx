// 手写 SVG 图表：不引图表库（Reflow 同款取舍）。
//
// 只从项目令牌取色（`--color-ok` / `--color-info` / `--color-warn` / `--color-bad`），
// 深浅主题自动跟随；图表本身不承载交互逻辑，点击回调由页面传。

import type { OrderState } from '@/lib/types';
import { fmtAmount } from '@/lib/format';
import { DataTable, type Column } from '@/components/ui/table';
import type { MonthPoint, PlatformStateRow, StateSlice } from './overview-model';
import { STATE_META, STATE_ORDER } from './overview-model';

export const STATE_COLOR: Record<OrderState, string> = {
  success: 'var(--color-ok)',
  pending: 'var(--color-info)',
  refunding: 'var(--color-warn)',
  refunded: 'var(--color-bad)',
  closed: 'var(--color-muted)',
};

export function money(n: number): string {
  return `¥${fmtAmount(n)}`;
}

export function percent(n: number): string {
  return `${(n * 100).toFixed(1)}%`;
}

/** 五态金额堆叠带：一条带子说清「钱花成了 / 在途 / 在退 / 退回 / 没成交」。 */
export function StateStrip({
  slices,
  onSelect,
}: {
  slices: StateSlice[];
  onSelect?: (state: OrderState) => void;
}) {
  const visible = slices.filter((slice) => slice.amountShare > 0);
  if (!visible.length) {
    return <div className="h-3 rounded-full bg-sunken" aria-hidden />;
  }
  return (
    <div className="flex h-3 w-full overflow-hidden rounded-full bg-sunken" role="img" aria-label="状态金额分布">
      {visible.map((slice) => (
        <button
          key={slice.key}
          type="button"
          className="h-full min-w-[2px] cursor-pointer transition-opacity hover:opacity-80"
          style={{ width: `${slice.amountShare * 100}%`, background: STATE_COLOR[slice.key] }}
          title={`${slice.meta.label} · ${money(slice.amount)} · ${percent(slice.amountShare)}`}
          aria-label={`${slice.meta.label} ${money(slice.amount)}`}
          onClick={() => onSelect?.(slice.key)}
        />
      ))}
    </div>
  );
}

const W = 720;
const H = 220;
const PAD = { top: 16, right: 12, bottom: 28, left: 48 };

function maxOf(points: MonthPoint[]): number {
  return Math.max(
    1,
    ...points.map((p) => p.paidAmount + p.refundAmount + p.pendingAmount + p.closedAmount),
  );
}

/** 月度柱：成功 / 退款 / 进行中 / 关闭四段堆叠。 */
export function MonthlyBars({
  points,
  onSelect,
}: {
  points: MonthPoint[];
  onSelect?: (monthKey: string) => void;
}) {
  const innerW = W - PAD.left - PAD.right;
  const innerH = H - PAD.top - PAD.bottom;
  const max = maxOf(points);
  const slot = innerW / Math.max(1, points.length);
  const barW = Math.max(4, Math.min(28, slot * 0.56));
  return (
    <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label="月度订单金额">
      {[0, 0.5, 1].map((ratio) => {
        const y = PAD.top + innerH * (1 - ratio);
        return (
          <g key={ratio}>
            <line x1={PAD.left} x2={W - PAD.right} y1={y} y2={y} stroke="var(--color-line)" strokeWidth={1} />
            <text x={PAD.left - 6} y={y + 4} textAnchor="end" fontSize={10} fill="var(--color-muted)">
              {fmtAmount(max * ratio)}
            </text>
          </g>
        );
      })}
      {points.map((point, index) => {
        const x = PAD.left + slot * index + (slot - barW) / 2;
        const segments: { key: OrderState; value: number }[] = [
          { key: 'success', value: point.paidAmount },
          { key: 'refunding', value: point.refundAmount },
          { key: 'pending', value: point.pendingAmount },
          { key: 'closed', value: point.closedAmount },
        ];
        let cursor = PAD.top + innerH;
        return (
          <g key={point.key} className="cursor-pointer" onClick={() => onSelect?.(point.key)}>
            <title>{`${point.key} · 成功 ${money(point.paidAmount)} · 退款 ${money(point.refundAmount)}`}</title>
            {segments.map((segment) => {
              const h = (segment.value / max) * innerH;
              cursor -= h;
              return h > 0 ? (
                <rect
                  key={segment.key}
                  x={x}
                  y={cursor}
                  width={barW}
                  height={h}
                  fill={STATE_COLOR[segment.key]}
                  rx={1.5}
                />
              ) : null;
            })}
            <text
              x={x + barW / 2}
              y={H - PAD.bottom + 14}
              textAnchor="middle"
              fontSize={10}
              fill="var(--color-muted)"
            >
              {point.label}
            </text>
          </g>
        );
      })}
    </svg>
  );
}

/** 月度趋势折线：成功金额与退款金额两条。 */
export function TrendLine({ points }: { points: MonthPoint[] }) {
  const innerW = W - PAD.left - PAD.right;
  const innerH = H - PAD.top - PAD.bottom;
  const max = Math.max(1, ...points.map((p) => Math.max(p.paidAmount, p.refundAmount)));
  const xOf = (index: number) =>
    PAD.left + (points.length <= 1 ? innerW / 2 : (innerW * index) / (points.length - 1));
  const yOf = (value: number) => PAD.top + innerH * (1 - value / max);
  const path = (pick: (p: MonthPoint) => number) =>
    points.map((p, i) => `${i === 0 ? 'M' : 'L'}${xOf(i).toFixed(1)},${yOf(pick(p)).toFixed(1)}`).join(' ');
  return (
    <svg viewBox={`0 0 ${W} ${H}`} className="w-full" role="img" aria-label="月度金额趋势">
      {[0, 0.5, 1].map((ratio) => {
        const y = PAD.top + innerH * (1 - ratio);
        return (
          <g key={ratio}>
            <line x1={PAD.left} x2={W - PAD.right} y1={y} y2={y} stroke="var(--color-line)" strokeWidth={1} />
            <text x={PAD.left - 6} y={y + 4} textAnchor="end" fontSize={10} fill="var(--color-muted)">
              {fmtAmount(max * ratio)}
            </text>
          </g>
        );
      })}
      <path d={path((p) => p.paidAmount)} fill="none" stroke="var(--color-ok)" strokeWidth={2.4} strokeLinejoin="round" />
      <path d={path((p) => p.refundAmount)} fill="none" stroke="var(--color-bad)" strokeWidth={1.8} strokeDasharray="4 3" />
      {points.map((point, index) => (
        <text
          key={point.key}
          x={xOf(index)}
          y={H - PAD.bottom + 14}
          textAnchor="middle"
          fontSize={10}
          fill="var(--color-muted)"
        >
          {point.label}
        </text>
      ))}
    </svg>
  );
}

/** 平台横向条：金额占比一眼看出结构。 */
export function PlatformBars({ rows }: { rows: PlatformStateRow[] }) {
  const max = Math.max(1, ...rows.map((row) => row.amount));
  return (
    <div className="flex flex-col gap-2.5">
      {rows.map((row) => (
        <div key={row.id} className="flex items-center gap-3 text-xs">
          <span className="w-16 shrink-0 text-fg2">{row.label}</span>
          <div className="h-2.5 flex-1 overflow-hidden rounded-full bg-sunken">
            <div
              className="flex h-full overflow-hidden rounded-full"
              style={{ width: `${(row.amount / max) * 100}%` }}
            >
              {STATE_ORDER.map((state, index) =>
                row.amounts[index] > 0 ? (
                  <div
                    key={state}
                    style={{
                      width: `${(row.amounts[index] / Math.max(1, row.amount)) * 100}%`,
                      background: STATE_COLOR[state],
                    }}
                    title={`${row.label} · ${state} · ${money(row.amounts[index])}`}
                  />
                ) : null,
              )}
            </div>
          </div>
          <span className="w-24 shrink-0 text-right tabular-nums text-fg">{money(row.amount)}</span>
          <span className="w-14 shrink-0 text-right tabular-nums text-muted">{percent(row.share)}</span>
        </div>
      ))}
    </div>
  );
}

/** 退款率半圆仪表。 */
export function Gauge({ rate }: { rate: number }) {
  const clamped = Math.max(0, Math.min(1, rate));
  const radius = 52;
  const circumference = Math.PI * radius;
  const dash = circumference * clamped;
  return (
    <svg viewBox="0 0 140 84" className="h-20 w-36" role="img" aria-label="退款率">
      <path
        d={`M 18 70 A ${radius} ${radius} 0 0 1 122 70`}
        fill="none"
        stroke="var(--color-sunken)"
        strokeWidth={10}
        strokeLinecap="round"
      />
      <path
        d={`M 18 70 A ${radius} ${radius} 0 0 1 122 70`}
        fill="none"
        stroke="var(--color-warn)"
        strokeWidth={10}
        strokeLinecap="round"
        strokeDasharray={`${dash} ${circumference}`}
      />
      <text x={70} y={62} textAnchor="middle" fontSize={20} fontWeight={600} fill="var(--color-fg)">
        {percent(clamped)}
      </text>
      <text x={70} y={78} textAnchor="middle" fontSize={10} fill="var(--color-muted)">
        退款率
      </text>
    </svg>
  );
}

/** 平台 × 状态金额矩阵（总览底部）：列定义交给共享 DataTable。 */
export function MatrixTable({ rows }: { rows: PlatformStateRow[] }) {
  const columns: Column<PlatformStateRow>[] = [
    {
      key: 'label',
      header: '平台',
      width: 80,
      cell: (row) => <span className="text-fg2">{row.label}</span>,
    },
    ...STATE_ORDER.map((state, index) => ({
      key: state,
      header: STATE_META[state].short,
      width: 92,
      align: 'right' as const,
      cell: (row: PlatformStateRow) => (
        <span className="tabular-nums text-fg2">
          {row.amounts[index] > 0 ? money(row.amounts[index]) : '—'}
        </span>
      ),
    })),
    {
      key: 'total',
      header: '合计',
      width: 100,
      align: 'right' as const,
      cell: (row) => (
        <span className="tabular-nums font-semibold text-fg">{money(row.amount)}</span>
      ),
    },
  ];
  return (
    <DataTable
      rows={rows}
      columns={columns}
      rowKey={(row) => row.id}
      dense
      empty="当前筛选下没有订单"
    />
  );
}
