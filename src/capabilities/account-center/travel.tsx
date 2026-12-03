// 猫猫旅行页签：**只读数据**。状态、奖励、地点、来信与旅行记录都在这里看，
// 派出 / 领取 / 自动旅行开关已移到「设置 → 自动任务」：
// 参与开关建立或停用这个账号的旅行定时任务，领取与派出由任务的「立即执行」
// 或定时触发完成。写操作不再出现在详情弹窗里。
import { useQuery } from '@tanstack/react-query';
import { cn } from '@/components/ui/button';
import { StateBlock } from '@/components/ui/form';
import { Notice, Tag } from '@/components/ui';
import { queryCmd } from '@/lib/cmd';
import { fmtAmount, fmtTime } from '@/lib/format';
import { errText } from '@/lib/ipc';
import type { AccountView, ActivityOverview, TravelState } from '@/lib/types';

const STATE_META: Record<TravelState, { label: string; tone: 'ok' | 'warn' | 'bad' | 'muted' }> = {
  idle: { label: '待派出', tone: 'muted' },
  traveling: { label: '旅行中', tone: 'muted' },
  arrived: { label: '已回来', tone: 'ok' },
  limit: { label: '今日上限', tone: 'warn' },
  unknown: { label: '状态未知', tone: 'bad' },
};

export function TravelCard({ account }: { account: AccountView }) {
  const overview = useQuery<ActivityOverview>({
    queryKey: ['activity', account.iid],
    queryFn: () => queryCmd('activity_overview', { iid: account.iid }),
    staleTime: 30_000,
    // 只读展示：定时任务的写入会推事件；这里低频重取兜底，不放刷新按钮
    refetchInterval: 60_000,
  });

  if (overview.isLoading) {
    return (
      <section className="border-t border-line px-3 py-2.5 text-xs text-muted">
        正在读取猫猫旅行状态…
      </section>
    );
  }
  if (overview.isError) {
    return (
      <section className="border-t border-line">
        <StateBlock
          kind="error"
          title="读取猫猫旅行失败"
          detail={errText(overview.error)}
          onRetry={() => overview.refetch()}
        />
      </section>
    );
  }

  const data = overview.data;
  if (!data) return null;
  const status = data.status;
  const state: TravelState = status.state ?? 'unknown';
  const meta = STATE_META[state];
  const records = data.records;
  const events = data.events;
  const buddyName = status.buddy_name ?? data.config.buddy_name;
  const locationName = status.location?.name;

  return (
    <section className="px-4 py-3">
      <div className="mb-1.5 flex flex-wrap items-center gap-2">
        <h3 className="text-xs font-semibold tracking-wide text-fg2">猫猫旅行</h3>
        {buddyName && <Tag tone="muted">{buddyName}</Tag>}
        <Tag tone={meta.tone}>{meta.label}</Tag>
        {status.daily_limit_reached && <Tag tone="warn">今日上限</Tag>}
        <span className="flex-1" />
        <span className="text-xs text-muted">操作见 设置 → 自动任务</span>
      </div>

      {/* 事实行只在旅途中/回来后有意义：待派出时全是一排「—」，直接不画 */}
      {(state === 'traveling' || state === 'arrived') && (
        <div className="mb-2 flex flex-wrap gap-x-6 gap-y-1 text-xs">
          <div>
            <div className="text-muted">{state === 'traveling' ? '预计回来' : '回来时间'}</div>
            <div className="tabular-nums">{fmtTime(status.arrive_at)}</div>
          </div>
          <div>
            <div className="text-muted">本次奖励</div>
            <div className="tabular-nums">
              {status.reward_credit === null ? '—' : `+${fmtAmount(status.reward_credit)}`}
            </div>
          </div>
          {locationName && (
            <div>
              <div className="text-muted">地点</div>
              <span className="block truncate">{locationName}</span>
            </div>
          )}
        </div>
      )}

      {status.letter && (
        <details className="mt-2 rounded-md border border-line bg-sunken px-2 py-1.5 text-xs text-muted">
          <summary className="cursor-pointer">Buddy 的来信</summary>
          <p className="mt-1 whitespace-pre-wrap text-fg2">{status.letter}</p>
        </details>
      )}

      {data.warnings.length > 0 && (
        <div className="mt-2">
          <Notice tone="warn">{data.warnings.join('；')}</Notice>
        </div>
      )}

      {/* 旅行记录：本机事件为主、平台记录折叠；限高滚动，数据再多也不把卡片撑长 */}
      {(events.length > 0 || records.length > 0) && (
        <div className="mt-2 border-t border-line pt-1.5">
          <div className="mb-1 flex items-baseline gap-2 text-xs text-muted">
            <span>旅行记录</span>
            <span className="flex-1" />
            <span className="tabular-nums">本机 {events.length} 条 · 平台 {records.length} 条</span>
          </div>
          <div className="flex max-h-36 flex-col gap-0.5 overflow-y-auto text-xs">
            {events.map((event, index) => (
              <div key={`${event.kind}-${event.at}-${index}`} className="flex items-baseline gap-2">
                <span className="tabular-nums text-muted">{fmtTime(event.at)}</span>
                <span
                  className={cn(
                    'w-14 shrink-0 font-medium',
                    event.kind === 'claim' ? 'text-ok' : 'text-fg2',
                  )}
                >
                  {event.kind === 'depart' ? '派出' : event.kind === 'arrive' ? '回来' : '领到'}
                </span>
                <span className="min-w-0 truncate text-fg2">{event.location || '—'}</span>
                {event.amount !== null && (
                  <span className="tabular-nums text-ok">+{fmtAmount(event.amount)}</span>
                )}
              </div>
            ))}
          </div>
          {records.length > 0 && (
            <details className="mt-1 text-xs text-muted">
              <summary className="cursor-pointer select-none">
                平台已完成旅行（{records.length}）
              </summary>
              <div className="mt-1 flex flex-col gap-0.5">
                {records.slice(0, 10).map((record, index) => (
                  <span key={record.record_id ?? index} className="tabular-nums">
                    {record.travel_date ?? fmtTime(record.arrive_at)} · {record.location_name ?? '—'} ·{' '}
                    {record.reward_credit === null ? '—' : `+${fmtAmount(record.reward_credit)}`}
                  </span>
                ))}
              </div>
            </details>
          )}
        </div>
      )}
    </section>
  );
}
