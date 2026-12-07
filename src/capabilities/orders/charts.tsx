// 手写图表：不引图表库（Reflow 同款取舍）。
//
// 柱图用 DOM 而不是 SVG：12 个月要等宽自适应，SVG 会把轴文字跟着视口一起缩放，
// 窗口一宽刻度就糊。这里网格与轴用绝对定位画在柱后面，柱高按百分比给，
// 字号永远是令牌字号，任何宽度下都清楚。
//
// 只从项目令牌取色（`--color-ok` / `--color-info` / `--color-warn` / `--color-bad`），
// 深浅主题自动跟随；图表本身不承载业务逻辑，点击回调由页面传。

import { useId } from 'react';
import type { OrderState } from '@/lib/types';
import { fmtAmount } from '@/lib/format';
import { cn, Tooltip } from '@/components/ui';
import { DataTable, type Column } from '@/components/ui/table';
import type { MonthPoint, PlatformStateRow, StateSlice } from './overview-model';
import { STATE_META, STATE_ORDER, niceMax, tickText } from './overview-model';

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

const TICKS = [0, 0.25, 0.5, 0.75, 1];

/** 五态金额堆叠带：一条带子说清「钱花成了 / 在途 / 在退 / 退回 / 没成交」。 */
export function StateStrip({
  slices,
  active = [],
  onSelect,
}: {
  slices: StateSlice[];
  /** 当前筛中的状态：其余分段压暗，一眼看出「这条带子被切过了」 */
  active?: OrderState[];
  onSelect?: (state: OrderState) => void;
}) {
  const visible = slices.filter((slice) => slice.amountShare > 0);
  if (!visible.length) {
    return <div className="h-2.5 rounded-full bg-sunken" aria-hidden />;
  }
  return (
    <div
      className="flex h-2.5 w-full gap-[2px] overflow-hidden rounded-full bg-sunken"
      role="group"
      aria-label="状态金额分布"
    >
      {visible.map((slice) => {
        const dim = active.length > 0 && !active.includes(slice.key);
        return (
          <button
            key={slice.key}
            type="button"
            aria-pressed={active.includes(slice.key)}
            aria-label={`${slice.meta.label} ${money(slice.amount)} ${percent(slice.amountShare)}`}
            className={cn(
              'h-full min-w-[3px] cursor-pointer rounded-full transition-opacity duration-[var(--dur-2)]',
              'hover:opacity-80',
              dim && 'opacity-30',
            )}
            // 段间留 2px 缝，宽度要把缝扣掉，否则末尾分段会被 overflow-hidden 裁掉一截
            style={{
              width: `calc(${slice.amountShare * 100}% - 2px)`,
              background: STATE_COLOR[slice.key],
            }}
            onClick={() => onSelect?.(slice.key)}
          />
        );
      })}
    </div>
  );
}

const PLOT_H = 196;
const LABEL_H = 20;

/**
 * 柱高只算「真实发生过的钱」：成功 + 退款 + 进行中。
 * 已关闭订单没有成交，把一笔大额关闭单画进来会让其他 11 个月压成几像素的孤峰，
 * 读图的人会以为那个月花了很多钱。「已关闭」的金额仍在 tooltip 与状态分布里保留。
 */
function totalOf(point: MonthPoint): number {
  return point.paidAmount + point.refundAmount + point.pendingAmount;
}

/** 单月柱：底段成功、上面依次退款 / 进行中 / 关闭；空月只留一条基线。 */
function MonthColumn({
  point,
  max,
  selected,
  onSelect,
}: {
  point: MonthPoint;
  max: number;
  selected: boolean;
  onSelect?: (monthKey: string) => void;
}) {
  const total = totalOf(point);
  const segments: { key: OrderState; value: number }[] = [
    { key: 'pending', value: point.pendingAmount },
    { key: 'refunding', value: point.refundAmount },
    { key: 'success', value: point.paidAmount },
  ];
  const detail =
    `${point.key} 发生额 ${money(total)}\n` +
    `成功 ${money(point.paidAmount)} · ${point.paidCount} 单\n` +
    `退款 ${money(point.refundAmount)} · 进行中 ${money(point.pendingAmount)}\n` +
    `已关闭 ${money(point.closedAmount)}（未计入柱高）\n` +
    (selected ? '再点一次取消月份筛选' : '点击锁定这个月');

  return (
    <Tooltip content={detail}>
      <button
        type="button"
        aria-pressed={selected}
        aria-label={`${point.key} 发生额 ${money(total)}`}
        onClick={() => onSelect?.(point.key)}
        className={cn(
          'group flex min-w-0 flex-1 cursor-pointer flex-col justify-end rounded-md transition-colors duration-[var(--dur-1)]',
          // 选中轨道从底部往上淡出：整列铺满底色会在高柱上方留一块突兀的矩形
          selected
            ? 'bg-linear-to-t from-accent-soft/80 to-transparent'
            : 'hover:bg-hover/70',
        )}
      >
        <span className="flex flex-1 flex-col justify-end px-[18%]">
          {total > 0 ? (
            <span
              className="bar-grow flex w-full flex-col overflow-hidden rounded-t-[3px]"
              style={{ height: `${(total / max) * 100}%` }}
            >
              {segments.map((segment) =>
                segment.value > 0 ? (
                  <span
                    key={segment.key}
                    style={{
                      height: `${(segment.value / total) * 100}%`,
                      background: STATE_COLOR[segment.key],
                    }}
                  />
                ) : null,
              )}
            </span>
          ) : (
            <span className="h-[2px] w-full rounded-full bg-line-strong" />
          )}
        </span>
        <span
          className={cn(
            'flex items-center justify-center text-[11px] tabular-nums',
            selected ? 'font-medium text-accent-strong' : 'text-muted',
          )}
          style={{ height: LABEL_H }}
        >
          {point.label}
        </span>
      </button>
    </Tooltip>
  );
}

/** 月度柱：成功 / 退款 / 进行中 / 关闭四段堆叠，点柱子按月筛选。 */
export function MonthlyBars({
  points,
  selected,
  onSelect,
}: {
  points: MonthPoint[];
  /** 已锁定的月份键 `YYYY-MM` */
  selected?: string;
  onSelect?: (monthKey: string) => void;
}) {
  const max = niceMax(Math.max(1, ...points.map(totalOf)));
  return (
    <div className="flex gap-2">
      {/* 纵轴：刻度贴着网格线居中，和右侧柱子共用同一条基线 */}
      <div className="relative w-11 shrink-0" style={{ height: PLOT_H }}>
        {TICKS.map((ratio) => (
          <span
            key={ratio}
            className="absolute right-0 -translate-y-1/2 text-[11px] tabular-nums text-muted"
            style={{ top: `${(1 - ratio) * 100}%` }}
          >
            {tickText(max * ratio, max)}
          </span>
        ))}
      </div>

      <div className="min-w-0 flex-1">
        <div className="relative">
          {TICKS.map((ratio) => (
            <span
              key={ratio}
              aria-hidden
              className={cn(
                'absolute inset-x-0 border-t',
                ratio === 0 ? 'border-line-strong' : 'border-line',
              )}
              style={{ top: `${(1 - ratio) * 100}%` }}
            />
          ))}
          <div className="relative flex items-stretch gap-1" style={{ height: PLOT_H }}>
            {points.map((point) => (
              <MonthColumn
                key={point.key}
                point={point}
                max={max}
                selected={selected === point.key}
                onSelect={onSelect}
              />
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

const TREND_W = 1000;
const TREND_H = 240;
const TREND_PAD = { top: 12, right: 8, bottom: 24, left: 44 };

/** 月度趋势折线：成功金额（实线 + 面积）与退款金额（虚线）。 */
export function TrendLine({ points }: { points: MonthPoint[] }) {
  // 同页可能出现两条趋势线，写死的渐变 id 会撞车；useId 保证每条各自拥有一个，
  // 顺手滤掉 React id 里的冒号/书名号，url(#...) 引用在 CSS/SVG 上下文都安全。
  const gradientId = `trend-ok-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`;
  const innerW = TREND_W - TREND_PAD.left - TREND_PAD.right;
  const innerH = TREND_H - TREND_PAD.top - TREND_PAD.bottom;
  const max = niceMax(Math.max(1, ...points.map((p) => Math.max(p.paidAmount, p.refundAmount))));
  const xOf = (index: number) =>
    TREND_PAD.left + (points.length <= 1 ? innerW / 2 : (innerW * index) / (points.length - 1));
  const yOf = (value: number) => TREND_PAD.top + innerH * (1 - value / max);
  const line = (pick: (p: MonthPoint) => number) =>
    points
      .map((p, i) => `${i === 0 ? 'M' : 'L'}${xOf(i).toFixed(1)},${yOf(pick(p)).toFixed(1)}`)
      .join(' ');
  const area = `${line((p) => p.paidAmount)} L${xOf(points.length - 1).toFixed(1)},${
    TREND_PAD.top + innerH
  } L${xOf(0).toFixed(1)},${TREND_PAD.top + innerH} Z`;

  return (
    <svg
      viewBox={`0 0 ${TREND_W} ${TREND_H}`}
      className="w-full"
      role="img"
      aria-label="月度金额趋势：成功金额与退款金额"
    >
      <defs>
        <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="var(--color-ok)" stopOpacity="0.18" />
          <stop offset="100%" stopColor="var(--color-ok)" stopOpacity="0" />
        </linearGradient>
      </defs>
      {TICKS.map((ratio) => {
        const y = TREND_PAD.top + innerH * (1 - ratio);
        return (
          <g key={ratio}>
            <line
              x1={TREND_PAD.left}
              x2={TREND_W - TREND_PAD.right}
              y1={y}
              y2={y}
              stroke={ratio === 0 ? 'var(--color-line-strong)' : 'var(--color-line)'}
              strokeWidth={1}
            />
            <text
              x={TREND_PAD.left - 6}
              y={y + 4}
              textAnchor="end"
              fontSize={11}
              fill="var(--color-muted)"
            >
              {tickText(max * ratio, max)}
            </text>
          </g>
        );
      })}
      <path d={area} fill={`url(#${gradientId})`} />
      <path
        d={line((p) => p.paidAmount)}
        fill="none"
        stroke="var(--color-ok)"
        strokeWidth={2.2}
        strokeLinejoin="round"
        strokeLinecap="round"
      />
      <path
        d={line((p) => p.refundAmount)}
        fill="none"
        stroke="var(--color-bad)"
        strokeWidth={1.6}
        strokeDasharray="4 3"
      />
      {points.map((point, index) => (
        <text
          key={point.key}
          x={xOf(index)}
          y={TREND_H - TREND_PAD.bottom + 15}
          textAnchor="middle"
          fontSize={11}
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
    <div className="flex flex-col gap-2">
      {rows.map((row) => (
        <div key={row.id} className="flex items-center gap-3 text-xs">
          <span className="w-16 shrink-0 truncate text-fg2" title={row.label}>
            {row.label}
          </span>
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
                  />
                ) : null,
              )}
            </div>
          </div>
          <span className="w-20 shrink-0 text-right tabular-nums font-medium text-fg">
            {money(row.amount)}
          </span>
          <span className="w-12 shrink-0 text-right tabular-nums text-muted">
            {percent(row.share)}
          </span>
        </div>
      ))}
    </div>
  );
}

/** 平台 × 状态金额矩阵（总览底部）：列定义交给共享 DataTable，合计行走 footer。 */
export function MatrixTable({ rows }: { rows: PlatformStateRow[] }) {
  const total = rows.reduce((sum, row) => sum + row.amount, 0);
  const shareTotal = rows.reduce((sum, row) => sum + row.share, 0);
  const stateTotals = STATE_ORDER.map((_, index) =>
    rows.reduce((sum, row) => sum + row.amounts[index], 0),
  );
  const columns: Column<PlatformStateRow>[] = [
    {
      key: 'label',
      header: '平台',
      width: 132,
      cell: (row) => <span className="font-medium text-fg">{row.label}</span>,
    },
    ...STATE_ORDER.map((state, index) => ({
      key: state,
      header: STATE_META[state].short,
      width: 92,
      align: 'right' as const,
      cell: (row: PlatformStateRow) => (
        <span className={cn('tabular-nums', row.amounts[index] > 0 ? 'text-fg2' : 'text-muted')}>
          {row.amounts[index] > 0 ? money(row.amounts[index]) : '—'}
        </span>
      ),
    })),
    {
      key: 'total',
      header: '合计',
      width: 104,
      align: 'right' as const,
      cell: (row) => (
        <span className="tabular-nums font-semibold text-fg">{money(row.amount)}</span>
      ),
    },
    {
      key: 'share',
      header: '占比',
      width: 128,
      cell: (row) => (
        <span className="flex items-center gap-2">
          <span className="h-1.5 w-14 overflow-hidden rounded-full bg-sunken">
            <span
              className="block h-full rounded-full bg-accent"
              style={{ width: `${row.share * 100}%` }}
            />
          </span>
          <span className="tabular-nums text-xs text-muted">{percent(row.share)}</span>
        </span>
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
      footer={
        rows.length > 0 ? (
          <tr className="bg-sunken/60">
            <td className="px-2 py-2 text-xs font-medium text-fg">合计</td>
            {stateTotals.map((value, index) => (
              <td
                key={STATE_ORDER[index]}
                className="px-2 py-2 text-right text-xs tabular-nums text-fg2"
              >
                {value > 0 ? money(value) : '—'}
              </td>
            ))}
            <td className="px-2 py-2 text-right text-xs font-semibold tabular-nums text-fg">
              {money(total)}
            </td>
            <td className="px-2 py-2 text-xs tabular-nums text-muted">
              {percent(shareTotal)}
            </td>
          </tr>
        ) : undefined
      }
    />
  );
}
