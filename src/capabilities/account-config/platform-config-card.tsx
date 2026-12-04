// 平台配置卡片：一张「平台 → 账号」表管完任务总闸与逐号细调。
//
// 整张卡片从账号任务页搬来；顶部只留搜索、筛选与恢复默认——添加账号、刷新状态属于
// 账号中心，定时任务属于账号任务页，都不在这里重复入口。筛选覆盖启停、签到与凭据/查询状态。
//
// 旧版把同一件事拆成两块（平台开关板 + 按账号微调），用户得自己在脑子里把
// 两处状态拼起来。现在平台行是整组总闸（对下面所有账号生效，是否决权），
// 账号行是这个号自己的开关（只能在总闸之内收窄），同一列就是同一个任务。
//
// 判据仍全部来自后端：能力表决定平台有哪些任务（不支持的列给置灰占位），
// 生效解析器决定每个账号每个任务到底跑不跑（被谁拦下就置灰并说明原因）。
// 页面不再自己算「平台 AND 账号」，也不缓存第二份布局。
import { useEffect, useMemo, useRef, useState } from 'react';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronDown, ChevronRight, Search } from 'lucide-react';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Button, Checkbox, Switch } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { confirmAction } from '@/components/ui/confirm';
import { toast } from '@/components/ui/toast';
import { usePlatformCapabilities } from '@/lib/capabilities';
import { featurePlatform } from '@/lib/features';
import { AccountDetailDialog } from '@/capabilities/account-center/detail';
import { groupAccounts } from '@/capabilities/account-center/platform-presentation';
import { sameBoard, toggleTask, toStored } from '@/capabilities/account-tasks/board';
import type {
  AccountView,
  BoardTask,
  EffectiveTask,
  FeatureGates,
  FeatureMatrix,
  StoredBoard,
  TaskBoard,
} from '@/lib/types';

type Flags = Record<string, boolean>;

/**
 * 功能开关列：控制账号中心动作按钮的入口，不参与自动任务结算。
 * 能力键用于「平台到底支不支持」，功能键用于读写开关本身（同一套键）。
 */
const GATE_FEATURES = [
  { key: 'token', label: '更新 Token', capability: 'renew' },
  { key: 'renew', label: '重扫客户端', capability: 'renew' },
  { key: 'reauth', label: '重新授权', capability: 'login' },
  { key: 'claim', label: '领取活动', capability: 'claim' },
] as const;
type Filter = 'all' | 'enabled' | 'disabled' | 'checkin-on' | 'checkin-off' | 'credential' | 'failed';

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

export function PlatformConfigCard() {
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
  const features = useQuery<FeatureMatrix>({
    queryKey: ['platform-features'],
    queryFn: () => queryCmd('platform_features'),
  });
  // 功能开关独立存一份 kv：总闸控按钮显隐，账号开关控单个号能不能用。
  const gates = useQuery<FeatureGates>({
    queryKey: ['account-feature-gates'],
    queryFn: () => queryCmd('account_feature_gates'),
  });
  const capabilities = usePlatformCapabilities();
  const rows = accounts.data ?? [];
  const tasks = board.data?.tasks ?? [];
  // 总闸的口径是平台本身，不能用筛选后的可见行——筛掉账号不该缩小它的作用范围。
  const allPlatformRows = (platform: string) =>
    rows.filter((row) => featurePlatform(row.platform, row.iid) === platform);

  // 功能开关原先单独占一张卡，和任务总闸并排时容易被当成同一件事；
  // 现在收进各平台自己的卡片里，只显示这家平台真正有的开关。
  const toggleFeature = (platform: string, feature: string, next: boolean) =>
    runBusy(`feature:${platform}:${feature}`, async () => {
      const cfg = await queryCmd('config_get').catch(() => null);
      if (!cfg) {
        toast('读不到当前配置，稍后再试一次');
        return;
      }
      const saved = await runCmd('config_set', {
        config: {
          ...cfg,
          features: {
            ...(cfg.features ?? {}),
            [platform]: { ...(cfg.features?.[platform] ?? {}), [feature]: next },
          },
        },
      });
      if (saved === undefined) return;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['platform-features'] }),
        qc.invalidateQueries({ queryKey: ['config'] }),
      ]);
    });

  // 搜索 / 筛选 / 勾选 / 折叠都只是这一页的视图状态，不落盘。
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState<Filter>('all');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  // 详情在本页弹窗：昵称即入口，不再跳到账号中心去翻同一个账号。
  const [detailIid, setDetailIid] = useState<string | null>(null);
  const detailAccount = rows.find((row) => row.iid === detailIid) ?? null;
  const current = useQuery<string[]>({
    queryKey: ['current'],
    queryFn: () => queryCmd('account_current'),
  });
  const currentSet = useMemo(() => new Set(current.data ?? []), [current.data]);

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
    // 总闸就是批量开关：拨一下把这一平台所有账号的同名开关一起拨过去。
    const targets = rows.filter((row) => featurePlatform(row.platform, row.iid) === platform);
    void runBusy(`gate-sync:${platform}:${task}`, async () => {
      const results = await Promise.all(
        targets.map((row) => {
          const flags = flagsOf(row.iid);
          flags[task] = enabled;
          return runCmd('account_task_flags_set', { iid: row.iid, flags });
        }),
      );
      if (results.some((result) => result === undefined)) return;
      await Promise.all([
        ...targets.map((row) =>
          qc.invalidateQueries({ queryKey: ['account-task-flags', row.iid] }),
        ),
        qc.invalidateQueries({ queryKey: ['account-task-effective'] }),
      ]);
    });
  };

  // ---- 功能开关：总闸管显示，账号开关管可用性 ----
  const gateOnFor = (platform: string, feature: string) =>
    gates.data?.platforms?.[platform]?.[feature] ?? true;
  const accountGateOn = (iid: string, feature: string) =>
    gates.data?.accounts?.[iid]?.[feature] ?? true;

  const toggleFeatureGate = (scope: 'platform' | 'account', key: string, feature: string, next: boolean) =>
    runBusy(`gate:${scope}:${key}:${feature}`, async () => {
      const saved =
        scope === 'platform'
          ? await runCmd('account_feature_gate_platform', {
              platform: key,
              feature,
              enabled: next,
            })
          : await runCmd('account_feature_gate_account', {
              iid: key,
              feature,
              enabled: next,
            });
      if (saved === undefined) return;
      qc.setQueryData(['account-feature-gates'], saved);
      // 总闸拨到哪，这一平台所有账号的同名开关跟着走，免得逐号再调一遍。
      if (scope === 'platform') {
        const targets = rows.filter((row) => featurePlatform(row.platform, row.iid) === key);
        await Promise.all(
          targets.map((row) =>
            runCmd('account_feature_gate_account', {
              iid: row.iid,
              feature,
              enabled: next,
            }),
          ),
        );
        qc.setQueryData(['account-feature-gates'], await queryCmd('account_feature_gates'));
      }
    });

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

  /** 启停写链：账号总开关 + 任务开关 + 功能开关一起落，账号行与平台总闸共用。 */
  const applyEnabled = async (row: AccountView, next: boolean) => {
    if ((await runCmd('account_set_enabled', { iid: row.iid, enabled: next })) === undefined)
      return false;
    const platform = featurePlatform(row.platform, row.iid);
    const flags = flagsOf(row.iid);
    for (const task of tasks) {
      if ((support[task.key] ?? []).includes(platform)) flags[task.key] = next;
    }
    if ((await runCmd('account_task_flags_set', { iid: row.iid, flags })) === undefined)
      return false;
    // 功能开关共用一份 kv，必须逐条写；并发写会互相覆盖前一条的结果。
    for (const feature of GATE_FEATURES) {
      if (
        (await runCmd('account_feature_gate_account', {
          iid: row.iid,
          feature: feature.key,
          enabled: next,
        })) === undefined
      )
        return false;
    }
    return true;
  };

  const toggleAll = (row: AccountView, next: boolean) =>
    runBusy(`enabled:${row.iid}`, async () => {
      if (!(await applyEnabled(row, next))) return;
      toast(next ? `已启用「${row.name}」` : `已停用「${row.name}」`);
      await Promise.all([
        invalidateAccountData(),
        qc.invalidateQueries({ queryKey: ['account-task-flags', row.iid] }),
        qc.invalidateQueries({ queryKey: ['account-feature-gates'] }),
      ]);
    });

  /** 平台总闸启停：逐号走同一条写链，整组共用一次提示与一次失效。 */
  const togglePlatformAll = (label: string, groupRows: AccountView[], next: boolean) =>
    runBusy(`platform-enabled:${label}`, async () => {
      for (const row of groupRows) {
        if (!(await applyEnabled(row, next))) return;
      }
      toast(
        next
          ? `已启用「${label}」的 ${groupRows.length} 个账号`
          : `已停用「${label}」的 ${groupRows.length} 个账号`,
      );
      await Promise.all([
        invalidateAccountData(),
        ...groupRows.map((row) =>
          qc.invalidateQueries({ queryKey: ['account-task-flags', row.iid] }),
        ),
        qc.invalidateQueries({ queryKey: ['account-feature-gates'] }),
      ]);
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

  // ---- 视图：搜索 / 筛选 ----
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return groupAccounts(rows)
      .map((group) => ({
        ...group,
        rows: group.rows.filter((row) => {
          if (needle && !`${row.name} ${row.platform_label} ${row.iid}`.toLowerCase().includes(needle))
            return false;
          if (filter === 'enabled') return row.enabled;
          if (filter === 'disabled') return !row.enabled;
          if (filter === 'checkin-on') return effective.data?.[row.iid]?.checkin?.enabled === true;
          if (filter === 'checkin-off') return effective.data?.[row.iid]?.checkin?.enabled !== true;
          if (filter === 'credential') {
            const kind = row.login?.kind;
            return (
              !row.has_secret ||
              kind === 'not_saved' ||
              kind === 'expired' ||
              kind === 'expiring_soon' ||
              kind === 'failed'
            );
          }
          if (filter === 'failed') return row.last_fail_at !== null || row.error !== null;
          return true;
        }),
      }))
      .filter((group) => group.rows.length > 0);
  }, [rows, query, filter, effective.data]);

  const toggleCheck = (iid: string, on: boolean) =>
    setSelected((current) => {
      const next = new Set(current);
      if (on) next.add(iid);
      else next.delete(iid);
      return next;
    });

  /**
   * 一格开关：平台卡的总闸，或账号行自己的开关。
   * 调用方只把这家平台支持的任务传进来，不支持的能力不再画占位开关。
   */
  const switchCell = (task: BoardTask, item: ListRow) => {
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

  const rowClass = 'grid items-center gap-2 px-3 py-2';
  const loading = board.isLoading || accounts.isLoading || features.isLoading;
  const failed = board.isError;

  return (
    <div className="rounded-[20px] border border-line bg-card p-4 shadow-card">
      {/* 顶部工具条：账号相关操作收敛在这里，不铺解释文字 */}
      <div className="flex flex-wrap items-center gap-2 pb-3">
        <h2 className="mr-1 text-md font-semibold tracking-tight text-fg">平台配置</h2>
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
            ['enabled', '已启用'],
            ['disabled', '已停用'],
            ['checkin-on', '签到已开'],
            ['checkin-off', '签到未开'],
            ['credential', '凭据异常'],
            ['failed', '查询失败'],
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
        /* 每个平台一张卡：只画它自己有的任务与显示开关，不给无关能力留占位列 */
        <div className="flex flex-col gap-3">
          {visible.map((group) => {
            const platformTasks = tasks.filter((task) =>
              (support[task.key] ?? []).includes(group.key),
            );
            const groupIids = group.rows.map((row) => row.iid);
            const groupChecked = groupIids.length > 0 && groupIids.every((iid) => selected.has(iid));
            const featureRow = features.data?.platforms.find((item) => item.key === group.key);
            const usableFeatures = (features.data?.features ?? [])
              .map((feature, index) => ({ feature, cell: featureRow?.cells[index] }))
              .filter(({ cell }) => cell?.available);
            const isCollapsed = collapsed.has(group.key);
            const wholePlatform = allPlatformRows(group.key);
            const allOn = wholePlatform.length > 0 && wholePlatform.every((row) => row.enabled);
            // 每家平台只画自己支持的功能开关列，不给无关入口留占位。
            const platformGates = GATE_FEATURES.filter((feature) =>
              capabilities.available(group.key, feature.capability),
            );
            const gridStyle = {
              gridTemplateColumns: `32px 40px minmax(180px, 1fr) 84px repeat(${platformTasks.length}, 104px) repeat(${platformGates.length}, 104px)`,
              minWidth: `${344 + (platformTasks.length + platformGates.length) * 104}px`,
            };
            const gateItem: ListRow = {
              kind: 'platform',
              key: `g:${group.key}`,
              platform: group.key,
              label: group.label,
              count: group.rows.length,
              dot: group.presentation.dot,
              tasks: platformTasks.length,
              collapsed: isCollapsed,
            };
            return (
              <section key={group.key} className="min-w-0 rounded-2xl border border-line bg-bg p-3">
                <header className="flex flex-wrap items-center gap-x-2 gap-y-2 pb-3">
                  <button
                    type="button"
                    aria-label={`${isCollapsed ? '展开' : '收起'}「${group.label}」的账号`}
                    aria-expanded={!isCollapsed}
                    onClick={() =>
                      setCollapsed((current) => {
                        const next = new Set(current);
                        if (next.has(group.key)) next.delete(group.key);
                        else next.add(group.key);
                        return next;
                      })
                    }
                    className="rounded-sm text-muted transition-colors duration-[var(--dur-1)] hover:text-fg"
                  >
                    {isCollapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
                  </button>
                  <span className={cn('h-2 w-2 shrink-0 rounded-full', group.presentation.dot)} aria-hidden />
                  <span className="text-sm font-semibold text-fg">{group.label}</span>
                  <span className="text-xs tabular-nums text-muted">{group.rows.length} 个账号</span>
                  {!isCollapsed && usableFeatures.length > 0 && (
                    <div className="ml-auto flex flex-wrap items-center gap-1.5">
                      {usableFeatures.map(({ feature, cell }) => (
                        <div
                          key={feature.key}
                          className="flex items-center gap-1.5 rounded-full border border-line bg-card px-2 py-1"
                        >
                          <span className="text-[11px] text-fg2">{feature.label}</span>
                          <Switch
                            checked={cell!.enabled}
                            disabled={!!busy}
                            label={`${group.label}：${feature.label}`}
                            hint={feature.hint}
                            size="sm"
                            onCheckedChange={(next) => void toggleFeature(group.key, feature.key, next)}
                          />
                        </div>
                      ))}
                    </div>
                  )}
                </header>

                {!isCollapsed && (
                  <div className="overflow-x-auto">
                    <div className={cn(rowClass, 'pb-2 text-[10px] font-medium tracking-wider text-muted')} style={gridStyle}>
                      <Checkbox
                        checked={groupChecked}
                        aria-label={`选择「${group.label}」的全部账号`}
                        onChange={(event) =>
                          setSelected((current) => {
                            const next = new Set(current);
                            for (const iid of groupIids) {
                              if (event.target.checked) next.add(iid);
                              else next.delete(iid);
                            }
                            return next;
                          })
                        }
                      />
                      <span>#</span>
                      <span>平台 / 账号</span>
                      <span>启停</span>
                      {platformTasks.map((task) => <span key={task.key}>{task.label}</span>)}
                      {platformGates.map((feature) => (
                        <span key={feature.key}>{feature.label}</span>
                      ))}
                    </div>

                    {(platformTasks.length > 0 || platformGates.length > 0) && (
                      <div className={cn(rowClass, 'rounded-xl bg-accent-soft/30')} style={gridStyle}>
                        <span />
                        <span />
                        <span className="text-xs text-muted">整组总闸</span>
                        <Switch
                          checked={allOn}
                          disabled={!!busy}
                          label={`${group.label}：启停（整组总闸）`}
                          hint={
                            allOn
                              ? '整组总闸：关掉后这个平台所有账号的自动任务都不跑'
                              : `整组总闸：${wholePlatform.filter((row) => row.enabled).length}/${wholePlatform.length} 个账号启用中，拨一下统一整组`
                          }
                          size="sm"
                          onCheckedChange={(next) =>
                            void togglePlatformAll(group.label, wholePlatform, next)
                          }
                        />
                        {platformTasks.map((task) => (
                          <div key={task.key}>{switchCell(task, gateItem)}</div>
                        ))}
                        {platformGates.map((feature) => (
                          <div key={feature.key}>
                            <Switch
                              checked={gateOnFor(group.key, feature.key)}
                              disabled={!!busy}
                              label={`${group.label}：${feature.label}（整组总闸）`}
                              hint="关掉后这个平台所有账号的对应按钮都不再显示"
                              size="sm"
                              onCheckedChange={(next) =>
                                void toggleFeatureGate('platform', group.key, feature.key, next)
                              }
                            />
                          </div>
                        ))}
                      </div>
                    )}

                    <div className="flex flex-col gap-1.5 pt-1.5">
                      {group.rows.map((row, index) => {
                        const item: ListRow = {
                          kind: 'account',
                          key: `a:${row.iid}`,
                          platform: group.key,
                          row,
                          index: index + 1,
                        };
                        return (
                          <div
                            key={item.key}
                            className={cn(
                              rowClass,
                              'rounded-xl bg-card transition-colors duration-[var(--dur-1)] hover:bg-hover/50',
                            )}
                            style={gridStyle}
                          >
                            <Checkbox
                              checked={selected.has(row.iid)}
                              aria-label={`选择「${row.name}」`}
                              onChange={(event) => toggleCheck(row.iid, event.target.checked)}
                            />
                            <span className="text-xs tabular-nums text-muted/70">
                              {String(index + 1).padStart(2, '0')}
                            </span>
                            <div className="flex min-w-0 items-center gap-2">
                              <button
                                type="button"
                                aria-label={`打开「${row.name}」的账号详情`}
                                onClick={() => setDetailIid(row.iid)}
                                className="min-w-0 truncate text-left text-sm font-medium text-fg transition-colors duration-[var(--dur-1)] hover:text-accent hover:underline underline-offset-2"
                              >
                                {row.name}
                              </button>
                              {!row.enabled && (
                                <span className="shrink-0 rounded-full bg-hover px-1.5 py-0.5 text-[10px] leading-none text-muted">
                                  已停用
                                </span>
                              )}
                            </div>
                            <Switch
                              checked={row.enabled}
                              disabled={!!busy}
                              label={`${row.name}：总开关`}
                              hint="关掉后这个账号的全部自动任务都不跑；手动操作不受影响"
                              size="sm"
                              onCheckedChange={(next) => void toggleAll(row, next)}
                            />
                            {platformTasks.map((task) => (
                              <div key={task.key}>{switchCell(task, item)}</div>
                            ))}
                            {platformGates.map((feature) => {
                              const platformVisible = gateOnFor(group.key, feature.key);
                              return (
                                <div key={feature.key}>
                                  <Switch
                                    checked={accountGateOn(row.iid, feature.key)}
                                    disabled={!!busy || !platformVisible || !row.enabled}
                                    label={`${row.name}：${feature.label}`}
                                    hint={
                                      !platformVisible
                                        ? '平台总闸已关，入口不显示'
                                        : !row.enabled
                                          ? '账号已停用'
                                          : '关掉后这个账号的对应按钮置灰不可点'
                                    }
                                    size="sm"
                                    onCheckedChange={(next) =>
                                      void toggleFeatureGate('account', row.iid, feature.key, next)
                                    }
                                  />
                                </div>
                              );
                            })}
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </section>
            );
          })}
        </div>
      )}
      {detailAccount && (
        <AccountDetailDialog
          key={detailAccount.iid}
          account={detailAccount}
          isCurrent={currentSet.has(detailAccount.iid)}
          onClose={() => setDetailIid(null)}
        />
      )}
    </div>
  );
}
