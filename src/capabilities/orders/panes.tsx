// 三个视图：总览（钱花在哪）、趋势（时间走势）、对比（平台结构）。
//
// 总览的阅读顺序就是钱的下落顺序：先看净支出这一条摘要，再看钱卡在哪个状态，
// 再看按月走势，最后才落到「哪个平台」。所以摘要条只有一处强调（净支出最大），
// 其余区块一律是「标题 + 口径 + 主体」，不再让每块都用同样的边框和字号争焦点。
//
// 图表只负责画，筛选联动由页面传入回调；表格一律走共享 DataTable。
//
// 容器语言对齐账户中心：外层卡片淡边框 + 轻阴影，卡中卡一律 ring-1 不套第二层边框，
// 状态标签用同款 ring-inset 小胶囊。hover 只换颜色/边框/阴影，不位移不缩放。

import type { ReactNode } from 'react';
import { Button, Card, SkeletonBlock, StateBlock, cn } from '@/components/ui';
import { DataTable, type Column } from '@/components/ui/table';
import type { OrderState } from '@/lib/types';
import {
  MatrixTable,
  MonthlyBars,
  PlatformBars,
  StateStrip,
  TrendLine,
  money,
  percent,
} from './charts';
import type { Breakdown, MonthPoint, PlatformStateRow } from './overview-model';
import { STATE_META, STATE_TONE, netFlowOf } from './overview-model';

// 共享 Button 自带悬停上浮与按下缩放；本页按统一 brief 收敛为纯颜色反馈。
// 与 page.tsx / filters.tsx 用同一份覆盖串，不改共享组件与其他页面。
const FLAT_BUTTON =
  'transition-colors duration-[var(--dur-1)] enabled:hover:translate-y-0 enabled:active:translate-y-0 enabled:active:scale-100';

// 账户中心卡片同款表面：淡边框、纯白底、轻阴影；hover 只换边框与阴影。
// Card 默认是 rounded-lg / bg-card，这里用 twMerge 覆成账户中心的 rounded-xl / bg-bg。
const ACCOUNT_CARD =
  'rounded-xl bg-bg account-card transition-[box-shadow,border-color] duration-[var(--dur-1)]';

// 卡中卡：账户中心用 ring-1 代替第二层 border 与阴影。
const INNER_CARD = 'rounded-xl bg-card/70 px-3 py-2.5 ring-1 ring-line/70';

// 状态胶囊：与账户中心登录标签同款 ring-inset 细边 + 语义色淡底。
const PILL_TONE: Record<'ok' | 'info' | 'warn' | 'bad' | 'muted' | 'accent', string> = {
  ok: 'bg-ok-soft text-ok ring-ok/20',
  info: 'bg-info-soft text-info ring-info/20',
  warn: 'bg-warn-soft text-warn ring-warn/20',
  bad: 'bg-bad-soft text-bad-strong ring-bad/20',
  muted: 'bg-sunken text-fg2 ring-line',
  accent: 'bg-accent-soft text-accent-strong ring-accent/20',
};

function StatusPill({ state, label }: { state: OrderState; label?: string }) {
  return (
    <span
      className={cn(
        'inline-flex max-w-full items-center rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset',
        PILL_TONE[STATE_TONE[state]],
      )}
    >
      <span className="truncate">{label ?? STATE_META[state].label}</span>
    </span>
  );
}

/** 区块标题：标题 + 口径说明同一行，说明永远比标题淡一档。 */
function BlockHead({
  title,
  note,
  aside,
}: {
  title: string;
  note?: string;
  aside?: ReactNode;
}) {
  return (
    <header className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
      <span className="text-sm font-semibold text-fg">{title}</span>
      {note ? <span className="text-xs text-muted">{note}</span> : null}
      {aside ? <span className="ml-auto text-xs text-muted">{aside}</span> : null}
    </header>
  );
}

/** 摘要卡的一格：hero 只有一格（净支出），其余同字号不抢焦点。 */
function Metric({
  label,
  value,
  sub,
  hero,
}: {
  label: string;
  value: string;
  sub: string;
  hero?: boolean;
}) {
  return (
    <>
      <div className="text-xs text-muted">{label}</div>
      <div
        className={cn(
          'mt-1 truncate font-semibold tabular-nums tracking-tight text-fg',
          hero ? 'text-3xl' : 'text-xl',
        )}
      >
        {value}
      </div>
      <div className="mt-0.5 truncate text-xs text-muted">{sub}</div>
    </>
  );
}

/** 顶部摘要：四张并排小卡片，账户中心卡片同款；净支出是唯一的 text-3xl。 */
function SummaryBar({ breakdown, platformCount }: { breakdown: Breakdown; platformCount: number }) {
  const paidShare = breakdown.count > 0 ? breakdown.paidCount / breakdown.count : 0;
  const net = netFlowOf(breakdown.netSpend);
  return (
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
      <Card className={cn(ACCOUNT_CARD, 'min-w-0')}>
        <Metric
          label={net.label}
          value={money(net.amount)}
          sub={`成功 ${money(breakdown.paidAmount)} − 已退款 ${money(breakdown.refundedAmount)}`}
          hero
        />
      </Card>
      <Card className={cn(ACCOUNT_CARD, 'min-w-0')}>
        <Metric
          label="交易成功"
          value={money(breakdown.paidAmount)}
          sub={`${breakdown.paidCount} 单 · 占 ${percent(paidShare)}`}
        />
      </Card>
      <Card className={cn(ACCOUNT_CARD, 'min-w-0')}>
        <Metric
          label="在途金额"
          value={money(breakdown.inFlightAmount)}
          sub="进行中 + 退款中"
        />
      </Card>
      <Card className={cn(ACCOUNT_CARD, 'min-w-0')}>
        <Metric
          label="订单总数"
          value={String(breakdown.count)}
          sub={`${platformCount} 个平台 · 已退款 ${money(breakdown.refundedAmount)}`}
        />
      </Card>
    </div>
  );
}

/** 柱图图例：只列画进柱子的三段，用状态胶囊而不是色点 + 文字。 */
function BarLegend() {
  return (
    <div className="flex flex-wrap items-center gap-2">
      {(['success', 'refunding', 'pending'] as const).map((state) => (
        <StatusPill key={state} state={state} />
      ))}
    </div>
  );
}

export function OverviewPane({
  breakdown,
  monthly,
  matrix,
  month,
  activeStates,
  totalOrders,
  loading,
  onState,
  onMonth,
  onFetchAll,
  onClearFilters,
}: {
  breakdown: Breakdown;
  monthly: MonthPoint[];
  matrix: PlatformStateRow[];
  /** 已锁定月份 `YYYY-MM`，空串表示不限 */
  month: string;
  activeStates: OrderState[];
  /** 未筛选的订单总数：区分「一条都没有」和「筛没了」 */
  totalOrders: number;
  loading?: boolean;
  onState: (state: OrderState) => void;
  onMonth: (monthKey: string) => void;
  onFetchAll?: () => void;
  onClearFilters?: () => void;
}) {
  if (loading) {
    return (
      <div className="flex flex-col gap-3" aria-busy="true">
        <Card className={ACCOUNT_CARD}>
          <SkeletonBlock rows={2} />
        </Card>
        <Card className={ACCOUNT_CARD}>
          <SkeletonBlock rows={3} />
        </Card>
        <Card className={ACCOUNT_CARD}>
          <SkeletonBlock rows={5} />
        </Card>
      </div>
    );
  }

  if (breakdown.count === 0) {
    return (
      <Card className={cn(ACCOUNT_CARD, 'p-0')}>
        {totalOrders === 0 ? (
          <StateBlock
            kind="empty"
            title="还没有订单"
            detail="在左侧选一个平台登录，点「抓取」把订单拉回来；抓到的订单会在这里按状态和月份归好。"
            action={
              onFetchAll ? (
                <Button variant="soft" onClick={onFetchAll} className={FLAT_BUTTON}>
                  抓取全部平台
                </Button>
              ) : undefined
            }
          />
        ) : (
          <StateBlock
            kind="empty"
            title="当前筛选下没有订单"
            detail="换个年份、状态或平台看看，也可以直接清掉筛选条件。"
            action={
              onClearFilters ? (
                <Button variant="soft" onClick={onClearFilters} className={FLAT_BUTTON}>
                  清除筛选
                </Button>
              ) : undefined
            }
          />
        )}
      </Card>
    );
  }

  const refundCount =
    breakdown.slices.find((slice) => slice.key === 'refunding')?.count ?? 0;
  const refundedCount = breakdown.slices.find((slice) => slice.key === 'refunded')?.count ?? 0;
  const avg = breakdown.count > 0 ? breakdown.amount / breakdown.count : 0;
  const top = matrix[0];
  const monthlyTotal = monthly.reduce(
    (sum, point) => sum + point.paidAmount + point.refundAmount + point.pendingAmount,
    0,
  );

  return (
    <div className="flex flex-col gap-3">
      <SummaryBar breakdown={breakdown} platformCount={matrix.length} />

      <Card className={ACCOUNT_CARD}>
        <BlockHead
          title="状态金额分布"
          note="占比分母 = 全部订单金额"
          aside={<span>点状态标签筛选</span>}
        />
        <div className="mt-3">
          <StateStrip slices={breakdown.slices} active={activeStates} onSelect={onState} />
        </div>
        <div className="mt-3 grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
          {breakdown.slices.map((slice) => {
            const active = activeStates.includes(slice.key);
            const empty = slice.amount === 0;
            return (
              <button
                key={slice.key}
                type="button"
                aria-pressed={active}
                className={cn(
                  'cursor-pointer text-left transition-colors duration-[var(--dur-1)]',
                  INNER_CARD,
                  'hover:bg-hover',
                  active && 'bg-accent-soft/60 ring-accent/30',
                )}
                onClick={() => onState(slice.key)}
              >
                <StatusPill state={slice.key} />
                <span
                  className={cn(
                    'mt-2 block truncate text-xl font-semibold tabular-nums',
                    empty ? 'text-muted' : 'text-fg',
                  )}
                >
                  {money(slice.amount)}
                </span>
                <span className="mt-0.5 block text-xs tabular-nums text-muted">
                  {slice.count} 单 · {percent(slice.amountShare)}
                </span>
              </button>
            );
          })}
        </div>
      </Card>

      <div className="flex flex-col gap-3 lg:flex-row">
        <Card className={cn(ACCOUNT_CARD, 'flex min-w-0 flex-1 flex-col')}>
          <BlockHead
            title="近 12 个月"
            note="发生额 = 成功 + 退款 + 进行中，不含未成交的关闭单"
            aside={
              <>
                <span className="tabular-nums text-fg2">{money(monthlyTotal)}</span> · 点柱子按月筛选
              </>
            }
          />
          <div className="mt-3 flex-1">
            <MonthlyBars points={monthly} selected={month} onSelect={onMonth} />
          </div>
          <div className="mt-4 border-t border-line pt-3">
            <BarLegend />
          </div>
        </Card>

        <Card className={cn(ACCOUNT_CARD, 'flex w-full flex-col lg:w-[272px] lg:shrink-0')}>
          <BlockHead title="退款率" note="含退款中与已退款" />

          {/* 主数字独占一块，不能被下面的小字稀释 */}
          <div className="mt-3 flex items-end gap-2">
            <span className="text-xl font-semibold leading-none tabular-nums tracking-tight text-fg">
              {(breakdown.refundRate * 100).toFixed(1)}
            </span>
            <span className="pb-0.5 text-sm text-muted">%</span>
          </div>
          <div className="mt-3 h-2 overflow-hidden rounded-full bg-sunken">
            <div
              className="h-full rounded-full bg-warn"
              style={{
                width: `${breakdown.refundRate * 100}%`,
                minWidth: breakdown.refundRate > 0 ? 4 : 0,
              }}
            />
          </div>
          <div className="mt-1.5 flex items-baseline justify-between gap-2 text-xs text-muted">
            <span className="tabular-nums">{refundCount + refundedCount} 单退款</span>
            <span className="tabular-nums">{money(breakdown.refundedAmount)}</span>
          </div>

          {/* 三格改成卡中卡：数值本身是主内容，标签只做注解；右栏窄时竖排避免截断 */}
          <div className="mt-4 grid grid-cols-3 gap-2 lg:grid-cols-1">
            <div className={INNER_CARD}>
              <div className="text-xs text-muted">平均单笔</div>
              <div className="mt-1 truncate text-sm font-semibold tabular-nums text-fg">
                {money(avg)}
              </div>
            </div>
            <div className={INNER_CARD}>
              <div className="text-xs text-muted">退款中</div>
              <div className="mt-1 truncate text-sm font-semibold tabular-nums text-fg">
                {money(breakdown.slices.find((slice) => slice.key === 'refunding')?.amount ?? 0)}
              </div>
            </div>
            <div className={INNER_CARD}>
              <div className="text-xs text-muted">已关闭</div>
              <div className="mt-1 truncate text-sm font-semibold tabular-nums text-fg">
                {money(breakdown.slices.find((slice) => slice.key === 'closed')?.amount ?? 0)}
              </div>
            </div>
          </div>

          {top ? (
            <div className="mt-auto border-t border-line pt-3">
              <div className="flex items-baseline justify-between gap-2">
                <span className="text-xs text-muted">平台集中度</span>
                <span className="text-xs tabular-nums text-muted">{percent(top.share)}</span>
              </div>
              <div className="mt-1.5 flex items-center gap-2">
                <span className="truncate text-sm font-medium text-fg">{top.label}</span>
                <span className="h-1.5 min-w-10 flex-1 overflow-hidden rounded-full bg-sunken">
                  <span
                    className="block h-full rounded-full bg-accent"
                    style={{ width: `${top.share * 100}%` }}
                  />
                </span>
              </div>
            </div>
          ) : null}
        </Card>
      </div>

      <Card className={cn(ACCOUNT_CARD, 'overflow-hidden p-0')}>
        <div className="px-4 py-3">
          <BlockHead title="平台 × 状态" note="按金额降序" />
        </div>
        <MatrixTable rows={matrix} />
      </Card>
    </div>
  );
}

export function TrendsPane({
  monthly,
  totalOrders,
  onClearFilters,
}: {
  monthly: MonthPoint[];
  totalOrders: number;
  onClearFilters?: () => void;
}) {
  // 空库也要有空态：12 行全 0 的明细会被读成「有数据，只是都是 0」
  if (!monthly.some((point) => point.count > 0)) {
    return (
      <Card className={cn(ACCOUNT_CARD, 'p-0')}>
        <StateBlock
          kind="empty"
          title={totalOrders === 0 ? '还没有订单' : '当前筛选下没有订单'}
          detail={
            totalOrders === 0
              ? '在左侧选一个平台登录，点「抓取」把订单拉回来。'
              : '换个年份、状态或平台看看。'
          }
          action={
            totalOrders > 0 && onClearFilters ? (
              <Button variant="soft" onClick={onClearFilters} className={FLAT_BUTTON}>
                清除筛选
              </Button>
            ) : undefined
          }
        />
      </Card>
    );
  }
  const refundRateOf = (point: MonthPoint) => {
    const denom = point.paidAmount + point.refundAmount;
    return denom > 0 ? point.refundAmount / denom : 0;
  };
  const columns: Column<MonthPoint>[] = [
    { key: 'label', header: '月份', width: 88, cell: (point) => point.key },
    {
      key: 'paid',
      header: '成功',
      width: 110,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-fg">{money(point.paidAmount)}</span>,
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
      cell: (point) => (
        <span className="tabular-nums text-muted">{money(point.closedAmount)}</span>
      ),
    },
    {
      key: 'rate',
      header: '退款率',
      width: 88,
      align: 'right',
      cell: (point) => (
        <span className="tabular-nums text-fg2">{percent(refundRateOf(point))}</span>
      ),
    },
    {
      key: 'count',
      header: '单数',
      width: 72,
      align: 'right',
      cell: (point) => <span className="tabular-nums text-fg2">{point.count}</span>,
    },
  ];
  return (
    <div className="flex flex-col gap-3">
      <Card className={ACCOUNT_CARD}>
        <BlockHead title="近 12 个月趋势" note="单位 ¥" aside="成功（实线） / 退款（虚线）" />
        <div className="mt-3">
          <TrendLine points={monthly} />
        </div>
      </Card>
      <Card className={cn(ACCOUNT_CARD, 'overflow-hidden p-0')}>
        <div className="px-4 py-3">
          <BlockHead title="逐月明细" note="最新月份在前" />
        </div>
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
    // 宽屏把「平台金额结构」与平台卡并排：三张卡竖排后内容更高，补掉原先下方大片空白。
    // 1.4fr 给堆叠条留足宽度（1440 下左栏约 660px，条长约 400px，分段仍读得出）。
    <div className="grid gap-3 xl:grid-cols-[1.4fr_1fr]">
      <Card className={cn(ACCOUNT_CARD, 'self-start')}>
        <BlockHead title="平台金额结构" note="按金额降序 · 分段颜色 = 状态" />
        <div className="mt-3">
          {matrix.length ? (
            <PlatformBars rows={matrix} />
          ) : (
            <p className="py-6 text-center text-xs text-muted">当前筛选下没有订单</p>
          )}
        </div>
      </Card>
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-1">
        {matrix.map((row) => {
          const denom = row.amounts[0] + row.amounts[2] + row.amounts[3];
          const rate = denom > 0 ? (row.amounts[2] + row.amounts[3]) / denom : 0;
          return (
            <div key={row.id} className={INNER_CARD}>
              <div className="flex items-baseline justify-between gap-2">
                <span className="truncate text-sm font-medium text-fg">{row.label}</span>
                <span className="text-right text-xs tabular-nums text-muted">{row.count} 单</span>
              </div>
              <div className="mt-3 text-right text-xl font-semibold tabular-nums text-fg">
                {money(row.amount)}
              </div>
              <div className="mt-1.5 flex items-center gap-2">
                <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-sunken">
                  <span
                    className="block h-full rounded-full bg-accent"
                    style={{ width: `${row.share * 100}%` }}
                  />
                </span>
                <span className="w-11 shrink-0 text-right text-xs tabular-nums text-muted">
                  {percent(row.share)}
                </span>
              </div>
              <div className="mt-4 flex items-center justify-between text-xs text-muted">
                <span>
                  成功 <span className="tabular-nums text-fg2">{money(row.amounts[0])}</span>
                </span>
                <span>
                  退款率 <span className="tabular-nums text-fg2">{percent(rate)}</span>
                </span>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
