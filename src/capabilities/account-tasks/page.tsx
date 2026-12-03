// 账号任务：一张列表管完「平台总闸」与「按账号细调」，下面接定时任务与内置任务。
// 账号运行参数（签到并发、超时、CodeBuddy 目录）已经搬到「账号配置」一级页。
//
// 旧版把同一件事拆成两块（平台开关板 + 按账号微调），用户得自己在脑子里把
// 两处状态拼起来；「各平台功能」又是另一个维度（账号中心显示哪些入口），
// 放在这里更像第三套开关。现在按「平台 → 账号」的层级摆成一列胶囊行：
//
//   平台行   = 这个平台的整组总闸（对下面所有账号生效，是否决权），可折叠
//   账号行   = 这个号自己的开关（只能在上面的总闸之内收窄），可勾选批量处理
//   同一列   = 同一个任务，扫一列就知道「谁会跑、谁被谁拦住」
//
// 判据仍全部来自后端：能力表决定平台有哪些任务（不支持的列给置灰占位），
// 生效解析器决定每个账号每个任务到底跑不跑（被谁拦下就置灰并说明原因）。
// 页面不再自己算「平台 AND 账号」，也不缓存第二份布局。
import { useEffect, useMemo, useRef, useState } from 'react';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronDown, ChevronRight, ExternalLink, Plus, RefreshCw, Search } from 'lucide-react';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Button, Checkbox, Switch } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { confirmAction } from '@/components/ui/confirm';
import { toast } from '@/components/ui/toast';
import { navigate } from '@/lib/nav';
import { groupAccounts } from '@/capabilities/account-center/platform-presentation';
import type { AccountView, BoardTask, EffectiveTask, StoredBoard, TaskBoard } from '@/lib/types';
import { ScheduleCard } from '@/capabilities/settings/page';
import { PlatformFeaturesList } from './features-list';
import { sameBoard, toggleTask, toStored } from './board';

type Flags = Record<string, boolean>;
type Filter = 'all' | 'disabled' | 'checkin-off';

/**
 * 列表里的一行：平台总闸行或账号行。
 *
 * 两者共用同一组列，平台行的任务格就是总闸——这样「总闸」和「账号开关」
 * 天然对齐在同一列上，不必再用两块界面表达同一件事。
 */
type ListRow =
  | {
      kind: 'platform';
      key: string;
      platform: string;
      label: string;
      count: number;
      dot: string;
      tasks: number;
      collapsed: boolean;
    }
  | { kind: 'account'; key: string; platform: string; row: AccountView; index: number };

export default function AccountTasksPage() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const accounts = useQuery<AccountView[]>({
    queryKey: ['accounts'],
    queryFn: () => queryCmd('account_list'),
  });
  const board = useQuery<TaskBoard>({
    queryKey: ['account-task-board'],
    queryFn: () => queryCmd('account_task_board'),
  });
  const effective = useQuery<Record<string, Record<string, EffectiveTask>>>({
    queryKey: ['account-task-effective'],
    queryFn: () => queryCmd('account_task_effective'),
    staleTime: 30_000,
  });
  const rows = accounts.data ?? [];
  const tasks = board.data?.tasks ?? [];

  // 搜索 / 筛选 / 勾选 / 折叠都只是这一页的视图状态，不落盘。
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState<Filter>('all');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());

  // 写盘期间的本地布局：拨一下立刻变，写失败回退到后端已落盘的那一份，
  // 界面不会停在一个「看起来保存成功、其实没写进去」的状态上。
  const [draft, setDraft] = useState<StoredBoard | null>(null);
  useEffect(() => {
    if (board.data) setDraft(toStored(board.data));
  }, [board.data]);

  /** 平台实际能跑的任务：不支持的格子给置灰占位，不给可用开关。 */
  const support = useMemo(() => {
    const map: Record<string, readonly string[]> = {};
    for (const entry of board.data?.support ?? []) map[entry.task] = entry.platforms;
    return map;
  }, [board.data]);

  /** 平台总闸是否开着：布局里没有这一格时按开处理（缺省不拦）。 */
  const gateOn = (platform: string, task: string) =>
    draft?.groups
      .find((group) => group.platform === platform)
      ?.items.find((item) => item.task === task)?.enabled ?? true;

  // 连续拨开关时不能靠 useBusy 排队：它在忙时会直接丢掉后来的动作，
  // 界面已经拨过去了、盘上却没写。这里只保留「最新一份」，一次写盘完成后再补写。
  const savingRef = useRef(false);
  const pendingRef = useRef<StoredBoard | null>(null);
  const flushBoard = async () => {
    if (savingRef.current) return;
    savingRef.current = true;
    try {
      while (pendingRef.current) {
        const next = pendingRef.current;
        pendingRef.current = null;
        const saved = await runCmd('account_task_board_set', { board: next });
        if (saved === undefined) {
          pendingRef.current = null;
          setDraft(board.data ? toStored(board.data) : null);
          break;
        }
        if (pendingRef.current === null) qc.setQueryData(['account-task-board'], saved);
        await qc.invalidateQueries({ queryKey: ['account-task-effective'] });
      }
    } finally {
      savingRef.current = false;
    }
  };

  const persist = (next: StoredBoard, previous: StoredBoard | null) => {
    if (previous && sameBoard(next, previous)) return;
    setDraft(next);
    pendingRef.current = next;
    void flushBoard();
  };

  const onToggleGate = (platform: string, task: string, enabled: boolean) => {
    if (!draft) return;
    persist(toggleTask(draft, platform, task, enabled), draft);
  };

  const resetBoard = async () => {
    if (
      !(await confirmAction({
        title: '恢复默认任务开关',
        message: '会按平台能力重新生成开关：所有平台总闸与账号开关都回到「默认全开」。',
      }))
    )
      return;
    void runBusy('board-reset', async () => {
      const saved = await runCmd('account_task_board_reset');
      if (saved === undefined) return;
      qc.setQueryData(['account-task-board'], saved);
      setDraft(toStored(saved));
      await qc.invalidateQueries({ queryKey: ['account-task-effective'] });
      toast('已恢复默认任务开关');
    });
  };

  // ---- 账号级细调 ----
  const flagQueries = useQueries({
    queries: rows.map((row) => ({
      queryKey: ['account-task-flags', row.iid],
      queryFn: () => queryCmd('account_task_flags', { iid: row.iid }),
      staleTime: 30_000,
      retry: false,
    })),
  });

  const flagsOf = (iid: string): Flags => {
    const at = rows.findIndex((row) => row.iid === iid);
    return { ...(flagQueries[at]?.data ?? {}) };
  };

  const toggleTaskForAccount = (row: AccountView, task: string, next: boolean) =>
    runBusy(`task:${row.iid}:${task}`, async () => {
      const flags = flagsOf(row.iid);
      flags[task] = next;
      if ((await runCmd('account_task_flags_set', { iid: row.iid, flags })) === undefined) return;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['account-task-flags', row.iid] }),
        qc.invalidateQueries({ queryKey: ['account-task-effective'] }),
      ]);
    });

  const toggleAll = (row: AccountView, next: boolean) =>
    runBusy(`enabled:${row.iid}`, async () => {
      if ((await runCmd('account_set_enabled', { iid: row.iid, enabled: next })) === undefined) return;
      toast(next ? `已启用「${row.name}」` : `已停用「${row.name}」`);
      await invalidateAccountData();
    });

  const invalidateAccountData = () =>
    Promise.all([
      qc.invalidateQueries({ queryKey: ['accounts'] }),
      qc.invalidateQueries({ queryKey: ['detail'] }),
      qc.invalidateQueries({ queryKey: ['account-task-effective'] }),
    ]);

  // ---- 账号级批量操作 ----
  const batch = (action: 'enable' | 'disable' | 'checkin-on') => {
    const iids = rows.filter((row) => selected.has(row.iid)).map((row) => row.iid);
    if (iids.length === 0) return;
    void runBusy(`batch:${action}`, async () => {
      const results = await Promise.all(
        iids.map((iid) =>
          action === 'checkin-on'
            ? runCmd('account_task_flags_set', { iid, flags: { ...flagsOf(iid), checkin: true } })
            : runCmd('account_set_enabled', { iid, enabled: action === 'enable' }),
        ),
      );
      if (results.some((result) => result === undefined)) return;
      await invalidateAccountData();
      setSelected(new Set());
      const label = action === 'checkin-on' ? '已打开签到' : action === 'enable' ? '已启用' : '已停用';
      toast(`${label} ${iids.length} 个账号`);
    });
  };

  const refreshStatus = () =>
    void runBusy('account-refresh', async () => {
      const report = await runCmd('account_refresh_all');
      if (report === undefined) return;
      toast('账号状态已刷新');
      await invalidateAccountData();
    });

  const openAccountCenter = (focus?: 'add' | string) => {
    if (focus === 'add') sessionStorage.setItem('aim.accountAdd', '1');
    else if (focus) sessionStorage.setItem('aim.focusAccount', focus);
    navigate('account-center');
  };

  // ---- 视图：搜索 / 筛选 ----
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return groupAccounts(rows)
      .map((group) => ({
        ...group,
        rows: group.rows.filter((row) => {
          if (needle && !`${row.name} ${row.platform_label} ${row.iid}`.toLowerCase().includes(needle))
            return false;
          if (filter === 'disabled') return !row.enabled;
          if (filter === 'checkin-off') return effective.data?.[row.iid]?.checkin?.enabled !== true;
          return true;
        }),
      }))
      .filter((group) => group.rows.length > 0);
  }, [rows, query, filter, effective.data]);

  const visibleIids = visible.flatMap((group) => group.rows.map((row) => row.iid));
  const allChecked = visibleIids.length > 0 && visibleIids.every((iid) => selected.has(iid));
  const toggleCheck = (iid: string, on: boolean) =>
    setSelected((current) => {
      const next = new Set(current);
      if (on) next.add(iid);
      else next.delete(iid);
      return next;
    });

  const listRows = useMemo<ListRow[]>(
    () =>
      visible.flatMap((platform) => [
        {
          kind: 'platform' as const,
          key: `g:${platform.key}`,
          platform: platform.key,
          label: platform.label,
          count: platform.rows.length,
          dot: platform.presentation.dot,
          tasks: tasks.filter((task) => (support[task.key] ?? []).includes(platform.key)).length,
          collapsed: collapsed.has(platform.key),
        },
        ...(collapsed.has(platform.key)
          ? []
          : platform.rows.map((row, index) => ({
              kind: 'account' as const,
              key: `a:${row.iid}`,
              platform: platform.key,
              row,
              index: index + 1,
            }))),
      ]),
    [visible, tasks, support, collapsed],
  );

  /**
   * 一格开关：平台行画总闸，账号行画账号自己的开关。
   *
   * 平台还没有这项能力时画一个置灰的关而不是「—」：列始终是齐的，
   * 用户能看到「这里将来会有签到」，能力表一放开，默认布局就把这一格补成真开关。
   */
  const switchCell = (task: BoardTask, item: ListRow) => {
    const capable = (support[task.key] ?? []).includes(item.platform);
    const label = item.kind === 'platform' ? item.label : item.row.name;
    if (!capable) {
      return (
        <Switch
          checked={false}
          disabled
          label={`${label}：${task.label}（平台暂不支持）`}
          hint={`「${label}」还没有「${task.label}」这项能力；平台支持后这一格会自动变成可用的开关`}
          size="sm"
          onCheckedChange={() => {}}
        />
      );
    }
    if (item.kind === 'platform') {
      return (
        <Switch
          checked={gateOn(item.platform, task.key)}
          disabled={!!busy || !draft}
          label={`${item.label}：${task.label}（整组总闸）`}
          hint="整组总闸：关掉后这个平台的这项任务全部不跑"
          size="sm"
          onCheckedChange={(next) => onToggleGate(item.platform, task.key, next)}
        />
      );
    }
    const verdict = effective.data?.[item.row.iid]?.[task.key];
    const flags = flagsOf(item.row.iid);
    const gate = gateOn(item.platform, task.key);
    // 账号自己的意图 = 这一格存的值，没存过就看任务注册表的默认值（签到默认不参与）。
    const own = (flags[task.key] ?? task.default_enabled) && gate;
    const blockedBy = verdict?.blocked_by ?? null;
    const frozen = blockedBy === 'platform' || blockedBy === 'account';
    // 任务前提（猫猫旅行还要在详情里打开自动旅行）不该把开关锁死：
    // 锁死等于用户没法表达「我想跑」，开关还会显示成关，点了也没反应。
    const checked = blockedBy === 'task_condition' ? own : (verdict?.enabled ?? own);
    return (
      <Switch
        checked={checked}
        disabled={!!busy || frozen}
        label={`${item.row.name}：${task.label}`}
        hint={blockedBy ? verdict?.reason : undefined}
        size="sm"
        onCheckedChange={(next) => void toggleTaskForAccount(item.row, task.key, next)}
      />
    );
  };

  // 列宽放在样式里而不是拼 Tailwind 类名：任务数量变化时不用改静态类。
  const gridStyle = {
    gridTemplateColumns: `32px 40px minmax(180px, 1fr) 84px repeat(${tasks.length}, 104px) 36px`,
  };
  const rowClass = 'grid items-center gap-2 px-3 py-2';
  const loading = board.isLoading || accounts.isLoading;
  const failed = board.isError;

  return (
    <div className="flex flex-col gap-3">
    <div className="rounded-[20px] border border-line bg-card p-4 shadow-card">
      {/* 顶部工具条：账号相关操作收敛在这里，不铺解释文字 */}
      <div className="flex flex-wrap items-center gap-2 pb-3">
        <h2 className="mr-1 text-md font-semibold tracking-tight text-fg">账号任务</h2>
        <label className="flex h-8 min-w-[190px] items-center gap-2 rounded-full border border-line bg-bg px-3">
          <Search size={13} className="shrink-0 text-muted" aria-hidden />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="搜索账号 / 平台"
            aria-label="搜索账号或平台"
            className="h-full min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted/70"
          />
        </label>
        <div className="flex items-center gap-0.5 rounded-full bg-hover/60 p-0.5">
          {([
            ['all', '全部'],
            ['disabled', '已停用'],
            ['checkin-off', '签到未开'],
          ] as const).map(([key, label]) => (
            <button
              key={key}
              type="button"
              onClick={() => setFilter(key)}
              aria-pressed={filter === key}
              className={cn(
                'rounded-full px-2.5 py-1 text-[11px] transition-colors duration-[var(--dur-1)]',
                filter === key ? 'bg-card text-fg shadow-card' : 'text-muted hover:text-fg',
              )}
            >
              {label}
            </button>
          ))}
        </div>
        <span className="flex-1" />
        <Button variant="soft" size="sm" disabled={!!busy} onClick={() => openAccountCenter('add')}>
          <Plus size={13} aria-hidden /> 添加账号
        </Button>
        <Button variant="ghost" size="sm" loading={busy === 'account-refresh'} disabled={!!busy} onClick={refreshStatus}>
          <RefreshCw size={13} aria-hidden /> 刷新状态
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={!!busy}
          onClick={() =>
            document.getElementById('account-task-schedule')?.scrollIntoView({ behavior: 'smooth' })
          }
        >
          定时任务
        </Button>
        <Button
          variant="ghost"
          size="sm"
          loading={busy === 'board-reset'}
          disabled={!!busy}
          onClick={() => void resetBoard()}
        >
          恢复默认
        </Button>
      </div>

      {/* 勾选后出现批量动作，避免常驻一排用不到的按钮 */}
      {selected.size > 0 && (
        <div className="mb-2 flex flex-wrap items-center gap-2 rounded-xl bg-accent-soft/40 px-3 py-2 text-xs">
          <span className="font-medium text-fg">已选 {selected.size} 个账号</span>
          <span className="flex-1" />
          <Button variant="soft" size="sm" disabled={!!busy} onClick={() => batch('enable')}>批量启用</Button>
          <Button variant="soft" size="sm" disabled={!!busy} onClick={() => batch('disable')}>批量停用</Button>
          <Button variant="soft" size="sm" disabled={!!busy} onClick={() => batch('checkin-on')}>批量打开签到</Button>
          <Button variant="ghost" size="sm" disabled={!!busy} onClick={() => setSelected(new Set())}>取消选择</Button>
        </div>
      )}

      {failed ? (
        <p className="py-8 text-center text-xs text-bad">
          读取账号配置失败：重启后端后再试（新增命令需要后端同步更新）
        </p>
      ) : loading ? (
        <p className="py-8 text-center text-xs text-muted">正在读取账号配置…</p>
      ) : rows.length === 0 ? (
        <p className="py-8 text-center text-xs text-muted">还没有账号，先到账号中心添加</p>
      ) : visible.length === 0 ? (
        <p className="py-8 text-center text-xs text-muted">没有符合条件的账号</p>
      ) : (
        <div className="overflow-x-auto">
          <div className="min-w-[860px]">
            {/* 表头：小字、宽字距，只给列定位，不重复说明 */}
            <div className={cn(rowClass, 'pb-2 text-[10px] font-medium tracking-wider text-muted')} style={gridStyle}>
              <Checkbox
                checked={allChecked}
                aria-label="全选当前列表的账号"
                onChange={(event) =>
                  setSelected(
                    event.target.checked
                      ? new Set(visibleIids)
                      : new Set([...selected].filter((iid) => !visibleIids.includes(iid))),
                  )
                }
              />
              <span>#</span>
              <span>平台 / 账号</span>
              <span>启停</span>
              {tasks.map((task) => <span key={task.key}>{task.label}</span>)}
              <span />
            </div>

            <div className="flex flex-col gap-1.5">
              {listRows.map((item) =>
                item.kind === 'platform' ? (
                  <div
                    key={item.key}
                    className={cn(rowClass, 'mt-2 rounded-xl bg-accent-soft/30 first:mt-0')}
                    style={gridStyle}
                  >
                    <span />
                    <button
                      type="button"
                      aria-label={`${item.collapsed ? '展开' : '收起'}「${item.label}」的账号`}
                      aria-expanded={!item.collapsed}
                      onClick={() =>
                        setCollapsed((current) => {
                          const next = new Set(current);
                          if (next.has(item.platform)) next.delete(item.platform);
                          else next.add(item.platform);
                          return next;
                        })
                      }
                      className="rounded-sm text-muted transition-colors duration-[var(--dur-1)] hover:text-fg"
                    >
                      {item.collapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                    </button>
                    <div className="flex min-w-0 items-center gap-2">
                      <span className={cn('h-2 w-2 shrink-0 rounded-full', item.dot)} aria-hidden />
                      <span className="truncate text-sm font-semibold text-fg">{item.label}</span>
                      <span className="shrink-0 text-xs tabular-nums text-muted">{item.count} 个账号</span>
                      <span className="shrink-0 rounded-full bg-hover px-1.5 py-0.5 text-[10px] leading-none text-muted">
                        {item.tasks > 0 ? '总闸' : '无自动任务'}
                      </span>
                    </div>
                    <span />
                    {tasks.map((task) => (
                      <div key={task.key}>{switchCell(task, item)}</div>
                    ))}
                    <span />
                  </div>
                ) : (
                  <div
                    key={item.key}
                    className={cn(
                      rowClass,
                      'rounded-xl bg-bg transition-colors duration-[var(--dur-1)] hover:bg-hover/50',
                    )}
                    style={gridStyle}
                  >
                    <Checkbox
                      checked={selected.has(item.row.iid)}
                      aria-label={`选择「${item.row.name}」`}
                      onChange={(event) => toggleCheck(item.row.iid, event.target.checked)}
                    />
                    <span className="text-xs tabular-nums text-muted/70">
                      {String(item.index).padStart(2, '0')}
                    </span>
                    <div className="flex min-w-0 items-center gap-2">
                      <span className="truncate text-sm font-medium">{item.row.name}</span>
                      {!item.row.enabled && (
                        <span className="shrink-0 rounded-full bg-hover px-1.5 py-0.5 text-[10px] leading-none text-muted">
                          已停用
                        </span>
                      )}
                    </div>
                    <Switch
                      checked={item.row.enabled}
                      disabled={!!busy}
                      label={`${item.row.name}：总开关`}
                      hint="关掉后这个账号的全部自动任务都不跑；手动操作不受影响"
                      size="sm"
                      onCheckedChange={(next) => void toggleAll(item.row, next)}
                    />
                    {tasks.map((task) => (
                      <div key={task.key}>{switchCell(task, item)}</div>
                    ))}
                    <button
                      type="button"
                      aria-label={`查看「${item.row.name}」的账号详情`}
                      title="查看账号详情"
                      onClick={() => openAccountCenter(item.row.iid)}
                      className="rounded-sm text-muted/60 transition-colors duration-[var(--dur-1)] hover:text-accent"
                    >
                      <ExternalLink size={13} />
                    </button>
                  </div>
                ),
              )}
            </div>
          </div>
        </div>
      )}
    </div>
    {/* 定时任务与内置任务：从设置里搬来，和上面的任务开关同属「账号任务」 */}
    <div id="account-task-schedule" className="flex flex-col gap-3 scroll-mt-6">
      <ScheduleCard />
    </div>
    {/* 平台功能入口：6 项显示开关，与自动任务不是一回事，但同属账号任务的配置面 */}
    <PlatformFeaturesList />
    </div>
  );
}
