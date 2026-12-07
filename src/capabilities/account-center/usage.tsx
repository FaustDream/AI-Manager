// 账号中心的「用量」一级标签：只展示 WorkBuddy 账号的本地读数与平台积分批次。
//
// 这里只回答问题，不做写操作。账号下拉决定看哪个号；默认跟随当前登录账号。
// 数据口径与原来的账号详情弹窗「用量」页完全一致：token 是本地估算，积分走平台接口。
import type { ReactNode } from 'react';
import { useQueries, useQuery } from '@tanstack/react-query';
import { queryCmd } from '@/lib/cmd';
import { fmtAmount, fmtTime } from '@/lib/format';
import { Hint, SkeletonBlock, StateBlock } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { DataTable, type Column } from '@/components/ui/table';
import type { AccountUsage, AccountView, RewardCredits, UsageModelRow } from '@/lib/types';
import { cacheHitRate, creditUsed, dayLabel, fmtCount, fmtToken } from './usage-presentation';

/** 按模型拆分的用量列；total 口径为输入 + 输出 + 缓存写入，不叠加 cache_read。 */
const usageModelColumns: Column<UsageModelRow>[] = [
  { key: 'model', header: '模型', truncate: true, cell: (row) => row.model },
  {
    key: 'total',
    header: 'Token',
    width: 110,
    align: 'right',
    className: 'tabular-nums',
    sortValue: (row) => row.totals.total,
    cell: (row) => fmtToken(row.totals.total),
  },
  {
    key: 'input',
    header: '输入',
    width: 110,
    align: 'right',
    className: 'tabular-nums',
    sortValue: (row) => row.totals.input,
    cell: (row) => fmtToken(row.totals.input),
  },
  {
    key: 'output',
    header: '输出',
    width: 110,
    align: 'right',
    className: 'tabular-nums',
    sortValue: (row) => row.totals.output,
    cell: (row) => fmtToken(row.totals.output),
  },
  {
    key: 'requests',
    header: '请求',
    width: 90,
    align: 'right',
    className: 'tabular-nums',
    cell: (row) => fmtCount(row.totals.requests),
  },
];

/**
 * 积分批次明细行：按包名聚合接口返回的 packages，末行是合计。
 * 发放/剩余直接取接口，已用 = 发放 − 剩余（下溢到 0），没有本地估算参与。
 */
type CreditPackageRow = {
  name: string;
  size: number;
  remain: number;
  used: number;
  total?: boolean;
};

const creditPackageColumns: Column<CreditPackageRow>[] = [
  {
    key: 'name',
    header: '积分包',
    truncate: true,
    className: 'max-w-[200px]',
    cell: (row) => row.name,
  },
  {
    key: 'size',
    header: '发放',
    align: 'right',
    cell: (row) => fmtAmount(row.size),
  },
  {
    key: 'remain',
    header: '剩余',
    align: 'right',
    cell: (row) => fmtAmount(row.remain),
  },
  {
    key: 'used',
    header: '已用',
    align: 'right',
    cell: (row) => fmtAmount(row.used),
  },
];

function Stat({
  label,
  value,
  tone,
  strong,
}: {
  label: string;
  value: string;
  tone?: 'ok' | 'warn' | 'bad';
  strong?: boolean;
}) {
  return (
    <div className="min-w-0 rounded-xl bg-bg/70 px-4 py-3 ring-1 ring-line/70">
      <div className="text-xs text-muted">{label}</div>
      <Hint
        content={value}
        focusable={false}
        className={cn(
          'mt-0.5 block truncate tabular-nums',
          strong ? 'text-xl font-semibold' : 'text-lg font-semibold',
          tone === 'ok' && 'text-ok',
          tone === 'warn' && 'text-warn',
          tone === 'bad' && 'text-bad',
        )}
      >
        {value}
      </Hint>
    </div>
  );
}

function CardTitle({ children, right }: { children: ReactNode; right?: ReactNode }) {
  return (
    <div className="flex flex-1 flex-wrap items-baseline gap-2">
      <h3 className="text-md font-semibold tracking-tight text-fg">{children}</h3>
      <span className="flex-1" />
      {right && <span className="text-xs text-muted">{right}</span>}
    </div>
  );
}

/** 用量页：关键数 → 按模型拆分 → 积分批次 → 近 30 天趋势。token 是本地估算，积分走平台接口。 */
function UsagePanel({
  data,
  reward,
}: {
  data: AccountUsage;
  reward: {
    data?: RewardCredits;
    isLoading: boolean;
    isError: boolean;
    error?: unknown;
  };
}) {
  const t = data.totals;
  const hit = cacheHitRate(t.input, t.cache_read);
  const models = [...data.models].sort((a, b) => b.totals.total - a.totals.total);
  const days = data.days;
  const maxDay = days.reduce((max, row) => Math.max(max, row.totals.total), 0);

  // 平台积分：同名包先合并发放/剩余，再逐包算「发放 − 剩余」，下溢到 0。
  const byName = new Map<string, { size: number; remain: number }>();
  for (const pkg of reward.data?.packages ?? []) {
    const prev = byName.get(pkg.name) ?? { size: 0, remain: 0 };
    prev.size += Number.isFinite(pkg.size) ? pkg.size : 0;
    prev.remain += Number.isFinite(pkg.remain) ? pkg.remain : 0;
    byName.set(pkg.name, prev);
  }
  const groups = [...byName].map(([name, v]) => ({
    name,
    size: v.size,
    remain: v.remain,
    used: Math.max(0, v.size - v.remain),
  }));
  // 合计与顶部 Stat 同为 creditUsed(groups)，不会两处口径打架。
  const creditRows: CreditPackageRow[] = groups.length
    ? [
        ...groups,
        {
          name: '合计',
          size: groups.reduce((sum, row) => sum + row.size, 0),
          remain: groups.reduce((sum, row) => sum + row.remain, 0),
          used: creditUsed(groups),
          total: true,
        },
      ]
    : [];
  // 接口未就绪或失败就给「—」，绝不拿本地 credit 顶替。
  const creditValue = !reward.isError && reward.data !== undefined ? creditUsed(groups) : null;

  return (
    <div className="flex flex-col gap-4">
      {/* 结论层：四个关键数。token 是本地估算，积分来自平台接口。 */}
      <div className="grid grid-cols-1 gap-px overflow-hidden rounded-lg border border-line bg-line sm:grid-cols-2 md:grid-cols-4">
        <Stat label="总 Token" value={fmtToken(t.total)} strong />
        <Stat label="输入 / 输出" value={`${fmtToken(t.input)} / ${fmtToken(t.output)}`} />
        <Stat label="缓存命中率" value={hit === null ? '—' : `${(hit * 100).toFixed(1)}%`} />
        <Stat
          label="积分消耗（当前批次）"
          value={creditValue === null ? '—' : fmtAmount(creditValue)}
        />
      </div>

      <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
        <div className="border-b border-line px-4 py-2.5">
          <CardTitle right={`共 ${models.length} 个模型`}>按模型拆分</CardTitle>
        </div>
        {models.length === 0 ? (
          <p className="px-4 py-6 text-sm text-muted">这段时间没有按模型记录的用量。</p>
        ) : (
          <div className="max-h-[40vh] overflow-auto">
            <DataTable
              columns={usageModelColumns}
              rows={models}
              rowKey={(row) => row.model}
              dense
              stickyHead
              className="text-sm"
              defaultSort={{ key: 'total', dir: 'desc' }}
            />
          </div>
        )}
      </section>

      {/* 平台积分批次：接口只回当前仍有余额的包，不把本地估算 credit 按模型硬拆。 */}
      <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
        <div className="border-b border-line px-4 py-2.5">
          <CardTitle
            right={
              reward.data && groups.length > 0
                ? `当前仍有余额 · ${groups.length} 个积分包`
                : undefined
            }
          >
            积分批次明细
          </CardTitle>
        </div>
        <p className="border-b border-line px-4 py-2 text-xs text-muted">
          仅统计平台接口返回的当前仍有余额的批次；已用尽的批次平台不再返回，不含历史耗尽部分。
        </p>
        {reward.isLoading && <p className="px-4 py-6 text-sm text-muted">正在读取平台积分明细…</p>}
        {reward.isError && (
          <p className="px-4 py-6 text-sm text-bad">
            平台积分明细读取失败：{String(reward.error)}；Token 数据不受影响。
          </p>
        )}
        {!reward.isLoading && !reward.isError && reward.data && (
          creditRows.length === 0 ? (
            <p className="px-4 py-6 text-sm text-muted">平台没有返回积分批次明细。</p>
          ) : (
            <div className="max-h-[40vh] overflow-auto">
              <DataTable
                columns={creditPackageColumns}
                rows={creditRows}
                rowKey={(row) => row.name}
                dense
                stickyHead
                className="text-sm"
                rowClassName={(row) => (row.total ? 'bg-sunken font-semibold' : '')}
              />
            </div>
          )
        )}
      </section>

      <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
        <div className="border-b border-line px-4 py-2.5">
          <CardTitle
            right={
              days.length > 0
                ? `${dayLabel(days[0].day)} ~ ${dayLabel(days[days.length - 1].day)}`
                : undefined
            }
          >
            近 30 天趋势
          </CardTitle>
        </div>
        {days.length === 0 ? (
          <p className="px-4 py-6 text-sm text-muted">最近 30 天没有用量记录。</p>
        ) : (
          <div className="px-4 py-4">
            {/* 轻量 div 条形：高度按当天 total 相对峰值的百分比，不引图表库。 */}
            <div className="flex h-24 items-stretch gap-1" role="group" aria-label="近 30 天每日 Token 用量">
              {days.map((row, index) => {
                const pct = maxDay > 0 ? (row.totals.total / maxDay) * 100 : 0;
                const showLabel = index === 0 || index === days.length - 1 || index % 5 === 0;
                return (
                  <div
                    key={row.day}
                    role="img"
                    aria-label={`${row.day}：${fmtToken(row.totals.total)} Token`}
                    className="flex min-w-0 flex-1 flex-col items-center gap-1"
                  >
                    <div className="flex h-16 w-full items-end">
                      <div
                        className="w-full rounded-t-sm bg-info transition-[height] duration-[var(--dur-4)]"
                        style={{ height: `${row.totals.total > 0 ? Math.max(3, pct) : 0}%` }}
                      />
                    </div>
                    <span className="h-4 text-[10px] leading-4 tabular-nums text-muted">
                      {showLabel ? dayLabel(row.day) : ''}
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </section>

      {data.read_at > 0 && (
        <p className="text-xs text-muted">
          读数于 {fmtTime(data.read_at)}；积分按平台接口的当前批次计算（发放−剩余），已用尽的批次平台不再返回，不含历史耗尽部分，以平台账单为准；Token 为本地估算。
        </p>
      )}
    </div>
  );
}

export default function UsagePage() {
  const accounts = useQuery<AccountView[]>({
    queryKey: ['accounts'],
    queryFn: () => queryCmd('account_list'),
  });

  // 只有 WorkBuddy 有本地用量统计；国际版共用 platform 键，靠 iid 区分。
  // 不提供账号切换：一屏并列显示每个账号的用量，各自查询互不拖累。
  const wbAccounts = (accounts.data ?? []).filter((account) => account.platform === 'workbuddy');

  // 每个账号两条查询（用量 + 积分），按下标与账号配对；一个账号失败不影响其他账号。
  const results = useQueries({
    queries: wbAccounts.flatMap((account) => [
      {
        queryKey: ['account_usage', account.iid],
        queryFn: () => queryCmd('account_usage', { iid: account.iid }),
        retry: false,
      },
      {
        queryKey: ['reward-credits', account.iid],
        queryFn: () => queryCmd('account_reward_credits', { iid: account.iid }),
        retry: false,
      },
    ]),
  });

  if (accounts.isLoading) return <SkeletonBlock rows={5} />;
  if (wbAccounts.length === 0) {
    return (
      <StateBlock
        kind="empty"
        title="暂不支持用量"
        detail="只有 WorkBuddy 账号有本地用量统计。"
      />
    );
  }

  return (
    <div className="flex flex-col gap-6">
      {wbAccounts.map((account, index) => {
        const usage = results[index * 2] as typeof results[number] & { data?: AccountUsage };
        const reward = results[index * 2 + 1] as typeof results[number] & { data?: RewardCredits };
        const name = account.alias?.trim() || account.name?.trim() || account.iid;
        return (
          <section
            key={account.iid}
            className="overflow-hidden rounded-lg border border-line bg-card shadow-card"
          >
            <div className="flex items-center gap-2 border-b border-line px-4 py-2.5">
              <span className="text-sm font-medium text-fg">{name}</span>
              <Hint className="truncate text-xs text-muted" content={account.iid}>
                {account.iid}
              </Hint>
            </div>
            <div className="p-4">
              {usage.isLoading && <SkeletonBlock rows={6} />}
              {usage.isError && (
                <StateBlock
                  kind="error"
                  title="用量读取失败"
                  detail={String(usage.error)}
                  onRetry={() => void usage.refetch()}
                />
              )}
              {/* refetch 失败时 React Query v5 会保留上次 data：错误态短路，避免错误与面板同时出现。 */}
              {!usage.isError &&
                (usage.data && !usage.data.available ? (
                  <StateBlock kind="empty" title="没有本地用量读数" detail={usage.data.note} />
                ) : (
                  usage.data?.available && <UsagePanel data={usage.data} reward={reward} />
                ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}
