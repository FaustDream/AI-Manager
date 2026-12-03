// 账号任务：平台级总闸（宏观）与账号级细调（微观）两层控制。
//
// 平台级：按平台分组摆开关，拖动能换平台 / 调顺序；开关只对自动执行生效，
// 用户当场点的手动操作始终可用（与账号总停用的语义一致）。
// 账号级：沿用原来的逐账号开关，按平台分组，只显示这个平台真能跑的任务；
// 平台总闸关掉时，账号级开关同步置灰并说明原因，避免「看着开、其实不跑」。
//
// 两层都由后端判据驱动：能力表说平台做不到的任务不生成开关，所有平台都不支持的
// 任务在默认布局里根本不存在——界面不会出现点了必然失败的开关。
import { useEffect, useMemo, useRef, useState } from 'react';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Section } from '@/components/ui/card';
import { Button, Hint, Switch } from '@/components/ui';
import { cn } from '@/components/ui/button';
import { confirmAction } from '@/components/ui/confirm';
import { toast } from '@/components/ui/toast';
import { featurePlatform } from '@/lib/features';
import type { AccountView, StoredBoard, TaskBoard } from '@/lib/types';
import { PlatformFeaturesPane } from './features-pane';
import { moveGroup, moveGroupTo, moveTask, sameBoard, toStored, toggleTask } from './board';
import { useBoardDrag, type BoardDrop } from './use-board-drag';

type Flags = Record<string, boolean>;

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
  const rows = accounts.data ?? [];

  // 拖拽期间的本地布局：松手即写盘，失败回退到后端已落盘的那一份，
  // 界面不会停在一个「看起来保存成功、其实没写进去」的顺序上。
  const [draft, setDraft] = useState<StoredBoard | null>(null);
  useEffect(() => {
    if (board.data) setDraft(toStored(board.data));
  }, [board.data]);

  const taskOf = useMemo(() => {
    const map = new Map<string, { label: string; hint: string }>();
    for (const task of board.data?.tasks ?? []) {
      map.set(task.key, { label: task.label, hint: task.hint });
    }
    return map;
  }, [board.data]);

  const support = useMemo(() => {
    const map: Record<string, readonly string[]> = {};
    for (const entry of board.data?.support ?? []) map[entry.task] = entry.platforms;
    return map;
  }, [board.data]);

  const platformLabels = useMemo(() => {
    const map: Record<string, string> = {};
    for (const group of board.data?.groups ?? []) map[group.platform] = group.label;
    for (const row of rows) map[featurePlatform(row.platform, row.iid)] ??= row.platform_label;
    return map;
  }, [board.data, rows]);

  const taskLabels = useMemo(() => {
    const map: Record<string, string> = {};
    for (const [key, task] of taskOf) map[key] = task.label;
    return map;
  }, [taskOf]);

  /** 平台总闸是否开着：布局里没有这个开关时按开处理（缺省不拦）。 */
  const gateOn = (platform: string, task: string) =>
    draft?.groups
      .find((group) => group.platform === platform)
      ?.items.find((item) => item.task === task)?.enabled ?? true;

  /** 平台实际能跑的任务：账号级开关只画这些，避免出现点了必然失败的开关。 */
  const tasksFor = (platform: string) =>
    (board.data?.tasks ?? []).filter((task) => (support[task.key] ?? []).includes(platform));

  // 连续点开关时不能靠 useBusy 排队：它在忙时会直接丢掉后来的动作，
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
          // 写盘失败：回到后端已落盘的那一份，界面不停在一个没保存成功的顺序上
          pendingRef.current = null;
          setDraft(board.data ? toStored(board.data) : null);
          break;
        }
        // 期间又改过就别覆盖查询缓存：那会把界面拉回上一份布局
        if (pendingRef.current === null) qc.setQueryData(['account-task-board'], saved);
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

  const onToggleBoard = (platform: string, task: string, enabled: boolean) => {
    if (!draft) return;
    persist(toggleTask(draft, platform, task, enabled), draft);
  };

  const onMoveTask = (platform: string, task: string, target: BoardDrop) => {
    if (!draft) return;
    const outcome = moveTask(draft, platform, task, target, { support, platformLabels, taskLabels });
    if (!outcome.ok) {
      toast(outcome.reason);
      return;
    }
    if (outcome.removedGroups.length > 0) {
      const names = outcome.removedGroups.map((key) => platformLabels[key] ?? key);
      toast(`「${names.join('、')}」已没有开关，分组已隐藏`);
    }
    persist(outcome.board, draft);
  };

  const onMoveGroup = (platform: string, target: string, before: boolean) => {
    if (!draft) return;
    const next = moveGroupTo(draft, platform, target, before);
    if (next) persist(next, draft);
  };

  const drag = useBoardDrag({ disabled: !!busy, onMoveTask, onMoveGroup });

  const moveGroupBy = (platform: string, delta: number) => {
    if (!draft) return;
    const next = moveGroup(draft, platform, delta);
    if (next) persist(next, draft);
  };

  /** 键盘微调：Alt+↑/↓ 在组内挪一个位置（拖拽的等价物）。 */
  const moveTaskBy = (platform: string, task: string, delta: number) => {
    if (!draft) return;
    const group = draft.groups.find((entry) => entry.platform === platform);
    if (!group) return;
    const at = group.items.findIndex((item) => item.task === task);
    const to = at + delta;
    if (at < 0 || to < 0 || to >= group.items.length) return;
    const target: BoardDrop = {
      kind: 'item',
      platform,
      task: group.items[to].task,
      before: delta < 0,
    };
    onMoveTask(platform, task, target);
  };

  const resetBoard = async () => {
    if (
      !(await confirmAction({
        title: '恢复默认任务开关',
        message: '会按平台能力重新生成开关布局：你拖动过的分组顺序、开关归属与开关状态都会被重置。',
      }))
    )
      return;
    void runBusy('board-reset', async () => {
      const saved = await runCmd('account_task_board_reset');
      if (saved === undefined) return;
      qc.setQueryData(['account-task-board'], saved);
      setDraft(toStored(saved));
      toast('已恢复默认任务开关布局');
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
      await qc.invalidateQueries({ queryKey: ['account-task-flags', row.iid] });
    });

  const toggleAll = (row: AccountView, next: boolean) =>
    runBusy(`enabled:${row.iid}`, async () => {
      if ((await runCmd('account_set_enabled', { iid: row.iid, enabled: next })) === undefined) return;
      toast(next ? `已启用「${row.name}」` : `已停用「${row.name}」`);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
      ]);
    });

  // 账号按平台分组：顺序跟平台开关板一致，板外的平台（如 CodeBuddy 系）排在最后
  const accountGroups = useMemo(() => {
    const order = new Map<string, number>();
    (board.data?.groups ?? []).forEach((group, index) => order.set(group.platform, index));
    const grouped = new Map<string, AccountView[]>();
    for (const row of rows) {
      const key = featurePlatform(row.platform, row.iid);
      const list = grouped.get(key) ?? [];
      list.push(row);
      grouped.set(key, list);
    }
    return [...grouped.entries()]
      .sort((a, b) => (order.get(a[0]) ?? 99) - (order.get(b[0]) ?? 99))
      .map(([key, list]) => ({
        key,
        label: platformLabels[key] ?? list[0]?.platform_label ?? key,
        rows: list,
      }));
  }, [rows, board.data, platformLabels]);

  const groups = draft?.groups ?? [];

  return (
    <div className="flex flex-col gap-5">
      <Section
        title="平台任务开关"
        note="按平台分组；拖动开关可换平台或调顺序，拖动组头调整平台顺序"
        actions={
          <Button
            variant="ghost"
            loading={busy === 'board-reset'}
            disabled={!!busy}
            onClick={() => void resetBoard()}
            title="按平台能力重新生成默认开关布局"
          >
            恢复默认
          </Button>
        }
      >
        {board.isLoading ? (
          <p className="py-6 text-center text-xs text-muted">正在读取任务开关…</p>
        ) : board.isError ? (
          <p className="py-6 text-center text-xs text-bad">
            读取任务开关失败：重启后端后再试（新增命令需要后端同步更新）
          </p>
        ) : groups.length === 0 ? (
          <div className="flex flex-col items-center gap-3 py-8 text-center">
            <p className="text-sm text-fg2">所有平台都没有可配置的任务开关</p>
            <p className="max-w-md text-xs text-muted">
              开关由平台能力表生成：平台做不了的任务不会给开关。如果你刚把开关都移走了，
              点「恢复默认」可以按能力表重新生成。
            </p>
            <Button variant="soft" onClick={() => void resetBoard()}>
              恢复默认
            </Button>
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            {groups.map((group) => {
              const isGroupDrop = drag.drop?.kind === 'group' && drag.drop.platform === group.platform;
              return (
                <div
                  key={group.platform}
                  data-board-group={group.platform}
                  className={cn(
                    'rounded-xl border border-line bg-bg/60 p-3 transition-colors duration-[var(--dur-1)]',
                    isGroupDrop && 'border-accent/40 bg-accent-soft/40',
                    drag.draggingGroup === group.platform && 'opacity-50',
                  )}
                >
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1 px-1 pb-2">
                    <button
                      type="button"
                      className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/50 transition-colors duration-[var(--dur-1)] hover:text-muted"
                      style={{ touchAction: 'none' }}
                      onPointerDown={(e) =>
                        drag.startGroupDrag(e, group.platform, platformLabels[group.platform] ?? '')
                      }
                      onKeyDown={(e) => {
                        if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
                        e.preventDefault();
                        moveGroupBy(group.platform, e.key === 'ArrowUp' ? -1 : 1);
                      }}
                      title="拖动调整平台顺序；键盘：Alt+↑ 上移 / Alt+↓ 下移"
                      aria-label={`调整「${platformLabels[group.platform] ?? group.platform}」分组的位置`}
                    >
                      ⠿
                    </button>
                    <h3 className="text-md font-semibold tracking-tight text-fg">
                      {platformLabels[group.platform] ?? group.platform}
                    </h3>
                    <span className="text-xs tabular-nums text-muted">{group.items.length} 个开关</span>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    {group.items.map((item) => {
                      const task = taskOf.get(item.task);
                      const isDropHere =
                        drag.drop?.kind === 'item' &&
                        drag.drop.platform === group.platform &&
                        drag.drop.task === item.task;
                      const before = isDropHere && drag.drop?.kind === 'item' && drag.drop.before;
                      return (
                        <div
                          key={item.task}
                          data-task={item.task}
                          data-board-platform={group.platform}
                          className={cn(
                            'flex min-w-[200px] max-w-[260px] flex-1 items-center gap-2 rounded-xl border border-line bg-card px-3 py-2 shadow-card transition-opacity duration-[var(--dur-1)]',
                            drag.draggingTask === item.task && 'opacity-40',
                          )}
                          style={
                            isDropHere
                              ? {
                                  boxShadow: before
                                    ? 'inset 3px 0 0 var(--color-accent)'
                                    : 'inset -3px 0 0 var(--color-accent)',
                                }
                              : undefined
                          }
                        >
                          <button
                            type="button"
                            className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/40 transition-colors duration-[var(--dur-1)] hover:text-muted"
                            style={{ touchAction: 'none' }}
                            onPointerDown={(e) =>
                              drag.startTaskDrag(e, group.platform, item.task, task?.label ?? item.task)
                            }
                            onKeyDown={(e) => {
                              if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
                              e.preventDefault();
                              moveTaskBy(group.platform, item.task, e.key === 'ArrowUp' ? -1 : 1);
                            }}
                            title="拖动换平台 / 调顺序；键盘：Alt+↑ 上移 / Alt+↓ 下移"
                            aria-label={`调整「${task?.label ?? item.task}」开关：拖动，或按 Alt+↑ / Alt+↓`}
                          >
                            ⠿
                          </button>
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-sm font-medium">{task?.label ?? item.task}</div>
                            <Hint content={task?.hint} focusable={false}>
                              <span className="block truncate text-[11px] leading-tight text-muted">
                                {item.enabled ? '自动执行中' : '已停用自动执行'}
                              </span>
                            </Hint>
                          </div>
                          <Switch
                            checked={item.enabled}
                            disabled={!!busy}
                            label={`${platformLabels[group.platform] ?? group.platform}：${task?.label ?? item.task}`}
                            hint={task?.hint}
                            size="sm"
                            onCheckedChange={(next) => onToggleBoard(group.platform, item.task, next)}
                          />
                        </div>
                      );
                    })}
                  </div>
                </div>
              );
            })}
            <p className="px-1 text-xs text-muted">
              只影响自动执行；平台做不了的任务不会出现在分组里，拖到不支持的平台会被拒绝并说明原因。
            </p>
          </div>
        )}
      </Section>

      <Section
        title="按账号微调"
        note="总停用管这个号的全部自动任务；逐项开关只停对应任务，手动操作不受影响"
        flush
      >
        {accounts.isLoading ? (
          <p className="px-4 py-6 text-center text-xs text-muted">正在读取账号…</p>
        ) : rows.length === 0 ? (
          <p className="px-4 py-6 text-center text-xs text-muted">还没有账号，先到账号中心添加</p>
        ) : (
          <div className="flex flex-col">
            {accountGroups.map((group) => {
              const platformTasks = tasksFor(group.key);
              return (
                <div key={group.key} data-account-group={group.key}>
                  <div className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-line bg-hover/40 px-4 py-2">
                    <h3 className="text-sm font-semibold text-fg">{group.label}</h3>
                    <span className="text-xs tabular-nums text-muted">{group.rows.length} 个账号</span>
                  </div>
                  {group.rows.map((row) => {
                    const flags = flagsOf(row.iid);
                    return (
                      <div
                        key={row.iid}
                        className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-line/60 px-4 py-2.5 text-sm last:border-b-0"
                      >
                        <div className="min-w-[160px] flex-1">
                          <div className="truncate font-medium">{row.name}</div>
                          <div className="truncate text-[11px] text-muted">{row.platform_label}</div>
                        </div>
                        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
                          <div className="flex flex-col items-center gap-1">
                            <Hint content="宏观开关：一次停掉这个账号的全部自动任务" focusable={false}>
                              <span className="text-[11px] text-muted">总停用</span>
                            </Hint>
                            <Switch
                              checked={row.enabled}
                              disabled={!!busy}
                              label={`${row.name}：总启用`}
                              hint="关掉后这个账号的所有自动任务都停"
                              size="sm"
                              onCheckedChange={(next) => void toggleAll(row, next)}
                            />
                          </div>
                          {platformTasks.map((task) => {
                            const gate = gateOn(group.key, task.key);
                            return (
                              <div key={task.key} className="flex flex-col items-center gap-1">
                                <Hint content={task.hint} focusable={false}>
                                  <span
                                    className={cn(
                                      'whitespace-nowrap text-[11px]',
                                      gate ? 'text-muted' : 'text-muted/60',
                                    )}
                                  >
                                    {task.label}
                                  </span>
                                </Hint>
                                <Switch
                                  checked={flags[task.key] !== false && gate}
                                  disabled={!!busy || !row.enabled || !gate}
                                  label={`${row.name}：${task.label}`}
                                  hint={
                                    !gate
                                      ? `「${group.label}」的平台任务开关已关闭，这个任务不会自动跑`
                                      : task.hint
                                  }
                                  size="sm"
                                  onCheckedChange={(next) =>
                                    void toggleTaskForAccount(row, task.key, next)
                                  }
                                />
                              </div>
                            );
                          })}
                          {platformTasks.length === 0 && (
                            <span className="text-[11px] text-muted">这个平台没有可自动执行的任务</span>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              );
            })}
          </div>
        )}
      </Section>

      <PlatformFeaturesPane />
    </div>
  );
}
