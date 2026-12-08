// 定时任务：所有自动任务按类型各一条，不再按账号建任务。
// 内置任务（会话扫描 / iPod 领奖 / 启动扫描）已并入同一张列表；
// 类型固定，所以没有添加、删除、改名和选动作这些入口，只改频率与启停。
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { Button } from '@/components/ui/button';
import { Section } from '@/components/ui/card';
import { Input, SkeletonBlock, StateBlock } from '@/components/ui/form';
import { Picker, Switch } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { featurePlatform } from '@/lib/features';
import type {
  AccountView,
  ActivityOverview,
  CapabilityMatrix,
  RuleKind,
  Schedule,
} from '@/lib/types';

/** 规则人话：与后端 `Schedule::rule_text()` 同一口径。 */
function ruleText(schedule: Schedule): string {
  if (schedule.kind === 'daily') return `每天 ${schedule.at ?? '—'}`;
  if (schedule.kind === 'startup') return '启动时';
  const minutes = schedule.minutes ?? (schedule.hours ?? 0) * 60;
  if (minutes <= 0) return '每隔 —';
  return minutes >= 60 && minutes % 60 === 0
    ? `每 ${minutes / 60} 小时`
    : `每 ${minutes} 分钟`;
}

function shortTs(ts: string | null): string {
  if (!ts) return '从未';
  const d = new Date(ts);
  if (Number.isNaN(d.getTime())) return ts;
  const p = (n: number) => String(n).padStart(2, '0');
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

export function ScheduleCard() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const list = useQuery<Schedule[]>({
    queryKey: ['schedules'],
    queryFn: () => queryCmd('schedule_list'),
  });

  // 猫猫旅行已是一条全局任务；这里只管哪些账号参与、去哪儿。
  const accounts = useQuery<AccountView[]>({
    queryKey: ['accounts'],
    queryFn: () => queryCmd('account_list'),
  });
  const travelAccounts = (accounts.data ?? []).filter(
    (row) => row.has_secret && featurePlatform(row.platform, row.iid) === 'workbuddy',
  );
  const overviews = useQueries({
    queries: travelAccounts.map((row) => ({
      queryKey: ['activity', row.iid],
      queryFn: () => queryCmd('activity_overview', { iid: row.iid }),
      staleTime: 30_000,
      retry: false,
    })),
  });
  const overviewOf = (iid: string): ActivityOverview | undefined =>
    overviews[travelAccounts.findIndex((row) => row.iid === iid)]?.data;

  const saveTravelPref = (row: AccountView, enabled: boolean, location: number | null) =>
    runBusy(`travel-pref:${row.iid}`, async () => {
      const saved = await runCmd('activity_pref_set', { iid: row.iid, enabled, location });
      if (saved === undefined) return;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['activity', row.iid] }),
        qc.invalidateQueries({ queryKey: ['account-task-effective'] }),
      ]);
      toast(enabled ? `「${row.name}」已参与自动旅行` : `「${row.name}」已退出自动旅行`);
    });

  const [editing, setEditing] = useState<string | null>(null);
  const [kind, setKind] = useState<RuleKind>('daily');
  const [at, setAt] = useState('08:30');
  const [every, setEvery] = useState('5');
  const [unit, setUnit] = useState<'minute' | 'hour'>('minute');

  const edit = (item: Schedule) => {
    setEditing(item.id);
    setKind(item.kind === 'startup' ? 'daily' : item.kind);
    setAt(item.at ?? '08:30');
    const minutes = item.minutes ?? (item.hours ?? 0) * 60;
    if (minutes > 0 && minutes % 60 === 0) {
      setUnit('hour');
      setEvery(String(minutes / 60));
    } else {
      setUnit('minute');
      setEvery(String(minutes || 5));
    }
  };

  const saveRule = (item: Schedule) =>
    runBusy(`schedule-save:${item.id}`, async () => {
      const saved = await runCmd('schedule_save', {
        input: {
          ...item,
          kind,
          at: kind === 'daily' ? at : null,
          minutes: kind === 'every' && unit === 'minute' ? Number(every) || 0 : null,
          hours: kind === 'every' && unit === 'hour' ? Number(every) || 0 : null,
        },
      });
      if (saved === undefined) return;
      toast(`${saved.name}：${ruleText(saved)}`);
      setEditing(null);
      qc.invalidateQueries({ queryKey: ['schedules'] });
    });

  const toggle = (item: Schedule) =>
    runBusy(`schedule-toggle:${item.id}`, async () => {
      const saved = await runCmd('schedule_save', { input: { ...item, enabled: !item.enabled } });
      if (saved === undefined) return;
      toast(`${saved.name} 已${saved.enabled ? '启用' : '停用'}`);
      qc.invalidateQueries({ queryKey: ['schedules'] });
    });

  const runNow = (item: Schedule) =>
    runBusy(`schedule-run:${item.id}`, async () => {
      const message = await runCmd('schedule_run', { id: item.id });
      if (message === undefined) return;
      toast(`${item.name}：${message}`);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['schedules'] }),
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['daily'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
        qc.invalidateQueries({ queryKey: ['activity'] }),
      ]);
    });

  // 状态刷新：云端校验凭据有效性（不重扫入库），与「刷新凭据」分开。
  const refreshStatusNow = () =>
    runBusy('status-now', async () => {
      const report = await runCmd('account_refresh_all');
      if (report === undefined) return;
      toast(
        `状态已刷新：${report.total} 个账号 · 云端确认 ${report.cloud_ok} · 回退本机 ${report.cloud_fallback} · 已过期 ${report.expired}`,
      );
      qc.invalidateQueries({ queryKey: ['accounts'] });
    });

  return (
    <Section
      title={<span className="text-md">定时任务</span>}
      note="每种任务一条，按类型执行；同一任务不会叠着跑，不同任务并行。"
      className="rounded-sm border-line-strong shadow-none"
      bodyClassName="p-4"
      actions={
        <Button
          size="sm"
          className="rounded-sm shadow-none"
          disabled={!!busy}
          onClick={refreshStatusNow}
        >
          立即刷新账号状态
        </Button>
      }
    >
      {travelAccounts.length > 0 && (
        <div className="mb-3 rounded-sm border border-line bg-bg px-3 py-2">
          <div className="flex flex-wrap items-baseline gap-2">
            <span className="text-sm font-medium">猫猫旅行领取参与账号</span>
            <span className="text-xs text-muted">
              开关只决定哪些账号参与；派出与领取由下面「猫猫旅行领取」这条任务统一执行
            </span>
          </div>
          {travelAccounts.map((row) => {
            const prefs = overviewOf(row.iid)?.prefs;
            const locations = overviewOf(row.iid)?.config.locations ?? [];
            return (
              <div key={row.iid} className="flex flex-wrap items-center gap-2 py-1.5 text-sm">
                <span className="w-40 shrink-0 truncate">{row.name}</span>
                <Switch
                  size="sm"
                  checked={prefs?.enabled ?? false}
                  disabled={!!busy || locations.length === 0}
                  label={`「${row.name}」参与自动旅行`}
                  onCheckedChange={(next) =>
                    void saveTravelPref(row, next, prefs?.location_id ?? locations[0]?.id ?? null)
                  }
                />
                <span className="text-xs text-fg2">自动旅行</span>
                {prefs?.enabled && locations.length > 0 && (
                  <Picker
                    label="旅行地点"
                    value={prefs.location_id === null ? '' : String(prefs.location_id)}
                    disabled={!!busy}
                    className="max-w-[240px]"
                    onValueChange={(next) =>
                      void saveTravelPref(row, true, next ? Number(next) : null)
                    }
                    options={locations.map((location) => ({
                      value: String(location.id),
                      label: `${location.name}${
                        location.duration_hours_min && location.duration_hours_max
                          ? `（${location.duration_hours_min}-${location.duration_hours_max}h）`
                          : ''
                      }`,
                    }))}
                  />
                )}
              </div>
            );
          })}
        </div>
      )}

      {list.isLoading && <SkeletonBlock rows={3} />}
      {!list.isLoading && (list.data ?? []).length === 0 && (
        <StateBlock
          kind="empty"
          title="还没有定时任务"
          detail="任务类型由内置注册表提供，按类型各一条，不需要新建。"
        />
      )}

      {(list.data ?? []).map((item) => (
        <div key={item.id} className="border-b border-line px-1 py-2 text-sm last:border-b-0">
          <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
            <span className="w-48 max-w-full truncate font-medium">{item.name}</span>
            <span className="w-24 text-xs tabular-nums text-muted">{ruleText(item)}</span>
            <span className="w-32 text-xs tabular-nums text-muted">
              上次运行：{shortTs(item.last_run)}
            </span>
            {item.next_at && (
              <span className="text-xs tabular-nums text-accent">
                预计下次 {shortTs(item.next_at)}
              </span>
            )}
            <span className="flex-1" />
            <label className="flex cursor-pointer items-center gap-1 text-xs text-fg2">
              <Switch
                checked={item.enabled}
                disabled={!!busy}
                label={`启用 ${item.name}`}
                size="sm"
                onCheckedChange={() => toggle(item)}
              />
              启用
            </label>
            {item.kind !== 'startup' && (
              <Button size="sm" className="rounded-sm shadow-none" disabled={!!busy} onClick={() => edit(item)}>
                {editing === item.id ? '取消编辑' : '编辑'}
              </Button>
            )}
            <Button
              size="sm"
              className="rounded-sm shadow-none"
              loading={busy === `schedule-run:${item.id}`}
              disabled={!!busy}
              onClick={() => runNow(item)}
            >
              立即执行
            </Button>
          </div>
          {editing === item.id && (
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <Picker
                label="执行频率"
                value={kind}
                disabled={!!busy}
                onValueChange={(next) => setKind(next as RuleKind)}
                options={[
                  { value: 'daily', label: '每天' },
                  { value: 'every', label: '每隔' },
                ]}
              />
              {kind === 'daily' ? (
                <Input
                  className="w-28"
                  type="time"
                  aria-label="触发时刻"
                  value={at}
                  onChange={(e) => setAt(e.target.value)}
                />
              ) : (
                <>
                  <Input
                    className="w-20"
                    type="number"
                    aria-label="间隔数值"
                    min={1}
                    max={unit === 'hour' ? 168 : 10080}
                    value={every}
                    onChange={(e) => setEvery(e.target.value)}
                  />
                  <Picker
                    label="间隔单位"
                    value={unit}
                    disabled={!!busy}
                    onValueChange={(next) => setUnit(next as 'minute' | 'hour')}
                    options={[
                      { value: 'minute', label: '分钟' },
                      { value: 'hour', label: '小时' },
                    ]}
                  />
                </>
              )}
              <Button
                size="sm"
                variant="primary"
                className="rounded-sm shadow-none"
                loading={busy === `schedule-save:${item.id}`}
                disabled={!!busy}
                onClick={() => saveRule(item)}
              >
                保存规则
              </Button>
            </div>
          )}
        </div>
      ))}

      <RefreshPolicyNote />
    </Section>
  );
}

/** 各平台的自动刷新节奏来自能力矩阵，与调度器同一份口径。 */
function RefreshPolicyNote() {
  const matrix = useQuery<CapabilityMatrix>({
    queryKey: ['capabilities'],
    queryFn: () => queryCmd('platform_capabilities'),
    staleTime: Infinity,
  });
  const policies = matrix.data?.refresh_policies ?? [];
  if (policies.length === 0) return null;
  const slow = policies.filter((p) => p.min_minutes > 0);
  const followers = policies.length - slow.length;

  return (
    <div className="mt-4 border-t border-line pt-3">
      <div className="flex flex-col gap-0.5">
        <h3 className="text-xs font-semibold text-fg2">各平台的自动刷新节奏</h3>
        <p className="text-xs text-muted">
          下面的间隔是上限；到点只查已超过平台最小间隔的账号，跳过是正常的限速。手动点「签到 · 积分」不受限制。
        </p>
      </div>
      <ul className="mt-2 flex flex-col gap-1 text-xs">
        {slow.map((p) => (
          <li key={p.platform} className="flex flex-wrap gap-x-3">
            <span className="w-36 shrink-0 text-fg2">{p.label}</span>
            <span className="tabular-nums text-fg2">最快 {p.min_minutes} 分钟一次</span>
            {p.note && <span className="text-muted">· {p.note}</span>}
          </li>
        ))}
        {followers > 0 && (
          <li className="flex flex-wrap gap-x-2">
            <span className="w-36 shrink-0 text-fg2">其余 {followers} 家</span>
            <span className="text-muted">跟随任务间隔（余额接口，可按分钟级刷新）</span>
          </li>
        )}
      </ul>
    </div>
  );
}
