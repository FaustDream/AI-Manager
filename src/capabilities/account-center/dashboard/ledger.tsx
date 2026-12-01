// 账目与用量：原仪表盘的图表区，收进账号中心后默认折叠成一行摘要。
//
// 为什么折叠：账号中心的主任务是「看号、动号」，图表放在首屏会把列表推到第二屏。
// 摘要行给三个数字（进账 / 消耗 / 余额），足够回答「这个月还够不够用」；
// 需要看形状时再展开——展开才建立区间与图表查询，收起时只有一处 flow 查询在跑。
//
// 区间只有一份（与展开后的三块共用），切区间不重置折叠状态。
import { useQuery } from '@tanstack/react-query';
import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import { Button, cn } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { CreditFlowChart } from '@/components/credit-flow';
import { CreditPlatformSplit } from '@/components/credit-platforms';
import { CreditTrend } from '@/components/credit-trend';
import { queryCmd } from '@/lib/cmd';
import { fmtAmount } from '@/lib/format';
import { useMemo } from 'react';
import type { AccountView, CreditFlowReport, TrendPoint } from '@/lib/types';
import { Metric, Segmented, SectionTitle } from './metric';
import { RangeControl, useRange } from './range';
import { SessionsSection } from './sessions-section';
import { UsageSection, useUsageQuery } from './usage-section';

export function Ledger({ accounts }: { accounts: AccountView[] }) {
  const [open, setOpen] = useState(false);
  // 默认最近 7 天：当天还没刷新积分时收支常常整排是 0
  const range = useRange(7);
  const usage = useUsageQuery(range);
  const [chartMode, setChartMode] = useState<'flow' | 'balance'>('flow');

  const flow = useQuery<CreditFlowReport>({
    queryKey: ['flow', range.from, range.to],
    queryFn: () => queryCmd('credit_flow', { from: range.from, to: range.to }),
    retry: false,
    refetchInterval: (query) => (query.state.error ? false : 5 * 60_000),
  });
  const trend = useQuery<TrendPoint[]>({
    queryKey: ['trend', range.from, range.to],
    queryFn: () => queryCmd('credit_trend', { from: range.from, to: range.to }),
    // 余额走势只在展开且切到「余额」时才查
    enabled: open && chartMode === 'balance',
    retry: false,
    refetchInterval: (query) => (query.state.error ? false : 5 * 60_000),
  });

  const points = flow.data?.total ?? [];
  const platforms = useMemo(
    () =>
      (flow.data?.platforms ?? []).filter(
        (row) => row.points.length > 0 && row.points.some((p) => p.earned > 0 || p.spent > 0),
      ),
    [flow.data],
  );
  const earned = useMemo(() => points.reduce((sum, p) => sum + p.earned, 0), [points]);
  const spent = useMemo(() => points.reduce((sum, p) => sum + p.spent, 0), [points]);
  const balance = useMemo(
    () => accounts.reduce((sum, row) => sum + (row.balance ?? 0), 0),
    [accounts],
  );

  return (
    <section
      className={cn(
        'rounded-xl bg-card shadow-card',
        'transition-shadow duration-[var(--dur-2)]',
      )}
      aria-label="账目与用量"
    >
      <header className="flex flex-wrap items-center gap-x-3 gap-y-2 px-5 py-4">
        <h2 className="text-md font-semibold tracking-tight text-fg">账目与用量</h2>
        <span className="text-xs text-muted">{range.label}</span>
        <span className="flex-1" />
        {/* 收起时也保留区间入口：摘要的三个数字就是按这个区间算的 */}
        <RangeControl range={range} />
        <Button
          size="sm"
          variant="ghost"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
        >
          {open ? '收起图表' : '展开图表'}
          <ChevronDown
            size={14}
            className={cn('transition-transform duration-[var(--dur-2)]', open && 'rotate-180')}
          />
        </Button>
      </header>

      {open ? (
        <div className="grid gap-4 px-5 pb-5 xl:grid-cols-2">
          <Card className="min-w-0 rounded-xl border-0 bg-sunken/70 p-4" aria-label="积分统计">
            <SectionTitle className="mb-3">积分统计</SectionTitle>
            <div className="grid grid-cols-2 gap-3">
              <Metric
                label={`进账 · ${range.label}`}
                value={fmtAmount(earned)}
                raw={earned}
                format={fmtAmount}
                tone="ok"
                hint="所选区间内全部账号收到的积分合计"
              />
              <Metric
                label={`消耗 · ${range.label}`}
                value={fmtAmount(spent)}
                raw={spent}
                format={fmtAmount}
                hint="所选区间内全部账号用掉的积分合计"
              />
            </div>
            <div className="mb-2 mt-5 flex flex-wrap items-center gap-2">
              <h4 className="text-xs font-semibold tracking-wide text-muted">
                积分{chartMode === 'flow' ? '收支' : '趋势'}
              </h4>
              <span className="flex-1" />
              <Segmented
                value={chartMode}
                options={[
                  { key: 'flow', label: '收支', title: '按天看进账与消耗（双向柱）' },
                  { key: 'balance', label: '余额', title: '按天看余额存量走势（折线）' },
                ]}
                onPick={(key) => setChartMode(key as 'flow' | 'balance')}
              />
            </div>
            {chartMode === 'flow' ? (
              flow.isLoading ? (
                <div className="h-[240px] skeleton-block rounded-lg bg-hover" />
              ) : (
                <CreditFlowChart points={points} platforms={platforms} />
              )
            ) : trend.isLoading ? (
              <div className="h-[240px] skeleton-block rounded-lg bg-hover" />
            ) : (
              <CreditTrend points={trend.data ?? []} />
            )}
            <div className="mt-3 border-t border-line pt-3">
              {flow.isLoading ? (
                <div className="h-[150px] skeleton-block rounded-lg bg-hover" />
              ) : (
                <CreditPlatformSplit flush platforms={platforms} note={range.label} />
              )}
            </div>
          </Card>

          <UsageSection query={usage} range={range} />
          <div className="min-w-0 xl:col-span-2">
            <SessionsSection range={range} />
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-baseline gap-x-8 gap-y-2 px-5 pb-4">
          <Slim label={`进账 · ${range.label}`} value={fmtAmount(earned)} tone="text-ok" />
          <Slim label={`消耗 · ${range.label}`} value={fmtAmount(spent)} />
          <Slim label="当前余额（全部账号）" value={fmtAmount(balance)} />
          <span className="flex-1" />
          <span className="text-xs text-muted">
            {flow.isLoading ? '读取账目中…' : '展开可看趋势、软件拆分与会话活跃'}
          </span>
        </div>
      )}
    </section>
  );
}

/** 摘要行里的小数字：标签在上、数值在下，避免与标题行抢同一行基线。 */
function Slim({ label, value, tone }: { label: string; value: string; tone?: string }) {
  return (
    <span className="flex flex-col gap-0.5">
      <span className="text-xs text-muted">{label}</span>
      <span className={cn('text-xl font-semibold tabular-nums tracking-tight', tone ?? 'text-fg')}>
        {value}
      </span>
    </span>
  );
}
