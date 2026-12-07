// 滴答清单任务台：全量快照（清单 / 文件夹 / 未完成任务 / 笔记 / 区间内已完成）、
// 单清单或聚合、父子树、四象限、筛选与视图记忆。
//
// 数据口径：
//   1. 一次 dida_snapshot 拿全部分区；某分区失败只进 errors，其余照常渲染。
//   2. 状态单一来源是页面状态，经 dida_view_get / dida_view_set 落本机 kv，不另写 localStorage。
//   3. 乐观更新只用于「勾选子项」这类本地可逆动作；跨设备写入一律等回执。
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Archive,
  CheckCheck,
  FolderInput,
  LayoutGrid,
  List,
  ListTodo,
  Pencil,
  Plus,
  RefreshCw,
  Trash2,
  X,
  type LucideIcon,
} from 'lucide-react';
import {
  Button,
  Checkbox,
  Field,
  Input,
  Notice,
  Picker,
  Section,
  SkeletonBlock,
  StateBlock,
  Switch,
  Tag,
  cn,
  confirmAction,
  toast,
} from '@/components/ui';
import { DataTable } from '@/components/ui/table';
import { queryCmd, runCmd } from '@/lib/cmd';
import type { DidaProject, DidaTask, DidaView } from '@/lib/types';
import { TaskEditor } from './editor';
import { ProjectDialog } from './projectDialog';
import { didaColumns, didaTrail, type DidaRow } from './columns';
import {
  compareTasks,
  filterSmartProjects,
  formatDueInZone,
  isCompleted,
  makeDebouncedSave,
  quadrantOf,
  sortedFlatten,
  type QuadrantKey,
} from './format';

type Tab = 'open' | 'done';
type Mode = 'list' | 'quadrant';

/** 归档区间：平台按完成时间取，给几个常用窗口而不是让用户填两个时间戳。 */
const RANGES = [
  { value: '7', label: '最近 7 天' },
  { value: '30', label: '最近 30 天' },
  { value: '90', label: '最近 90 天' },
];

/** 任务行低透明度语义底色：高=红、中=橙、低=蓝、无=透明；不用大面积高饱和填充。 */
const ROW_PRIORITY_BG: Record<number, string> = {
  5: 'bg-bad-soft/60',
  3: 'bg-warn-soft/60',
  1: 'bg-info-soft/60',
  0: '',
};

const QUADRANTS: {
  key: QuadrantKey;
  title: string;
  soft: string;
  bar: string;
}[] = [
  { key: 'I', title: '重要且紧急', soft: 'bg-bad-soft/50', bar: 'bg-bad' },
  { key: 'II', title: '重要不紧急', soft: 'bg-warn-soft/50', bar: 'bg-warn' },
  { key: 'III', title: '不重要但紧急', soft: 'bg-info-soft/50', bar: 'bg-info' },
  { key: 'IV', title: '不重要不紧急', soft: 'bg-ok-soft/50', bar: 'bg-ok' },
];

const isoAt = (daysFromNow: number) => {
  const dt = new Date(Date.now() + daysFromNow * 86400000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${dt.getFullYear()}-${pad(dt.getMonth() + 1)}-${pad(dt.getDate())}T${pad(dt.getHours())}:${pad(dt.getMinutes())}:00+0800`;
};

/** 删除后重建用的字段快照。平台没有恢复接口，只能按原样再建一条。 */
interface DeletedSnapshot {
  task: DidaTask;
  childIds: string[];
}

export default function DidaPage() {
  const qc = useQueryClient();

  // ---- 视图记忆：初始值先落默认，后端白名单清洗值回来后回填 ----
  const [projectId, setProjectId] = useState('');
  const [tab, setTab] = useState<Tab>('open');
  const [mode, setMode] = useState<Mode>('list');
  const [range, setRange] = useState('30');
  const [search, setSearch] = useState('');
  const [priority, setPriority] = useState('');
  const [tag, setTag] = useState('all');
  const [showCompleted, setShowCompleted] = useState(false);

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [editing, setEditing] = useState<DidaTask | null>(null);
  const [editorOpen, setEditorOpen] = useState(false);
  const [childParent, setChildParent] = useState<string | undefined>();
  const [moveTarget, setMoveTarget] = useState('');
  const [undo, setUndo] = useState<DeletedSnapshot | null>(null);

  const [projectDialogOpen, setProjectDialogOpen] = useState(false);
  const [editingProject, setEditingProject] = useState<DidaProject | null>(null);
  const [showTokenGate, setShowTokenGate] = useState(false);

  // ---- 后端数据 ----
  const stateQ = useQuery({
    queryKey: ['dida-state'],
    queryFn: () => queryCmd('dida_state'),
    staleTime: Infinity,
    retry: false,
  });
  const configured = stateQ.data?.configured ?? false;
  const stateError = stateQ.data?.error ?? null;

  const snapshotQ = useQuery({
    queryKey: ['dida-snapshot', range],
    queryFn: () => queryCmd('dida_snapshot', { from: isoAt(-Number(range)), to: isoAt(1) }),
    enabled: configured,
    refetchOnWindowFocus: false,
  });
  const optionsQ = useQuery({
    queryKey: ['dida-options'],
    queryFn: () => queryCmd('dida_list_options'),
    enabled: configured,
    staleTime: Infinity,
    retry: false,
  });

  const projects = snapshotQ.data?.projects ?? [];
  const groups = snapshotQ.data?.groups ?? [];
  const tasks = snapshotQ.data?.tasks ?? [];
  const notes = snapshotQ.data?.notes ?? [];
  const completed = snapshotQ.data?.completed ?? [];
  // 口令解密失败时 state 与 snapshot 会给出同一条原因，只保留带重填入口的那条。
  const errors = (snapshotQ.data?.errors ?? []).filter(
    (err) => !(stateError && err.partition === 'token'),
  );

  // ---- 视图记忆：首次读回后端清洗值；之后状态变更防抖落 kv，隐藏/卸载前 flush ----
  const viewQ = useQuery({
    queryKey: ['dida-view'],
    queryFn: () => queryCmd('dida_view_get'),
    staleTime: Infinity,
    retry: false,
  });
  const hydratedRef = useRef(false);
  useEffect(() => {
    if (hydratedRef.current || !viewQ.data) return;
    hydratedRef.current = true;
    const v = viewQ.data;
    setProjectId(v.project_id);
    setTab(v.tab === 'done' ? 'done' : 'open');
    setMode(v.mode === 'quadrant' ? 'quadrant' : 'list');
    setRange(v.range || '30');
    setSearch(v.search);
    setPriority(v.priority);
    setTag(v.tag || 'all');
    setShowCompleted(v.show_completed);
  }, [viewQ.data]);

  const buildView = (): DidaView => ({
    project_id: projectId,
    tab,
    mode,
    range,
    search,
    priority,
    tag,
    show_completed: showCompleted,
  });
  const viewRef = useRef<DidaView>(buildView());
  viewRef.current = buildView();

  const debRef = useRef<ReturnType<typeof makeDebouncedSave> | null>(null);
  useEffect(() => {
    const deb = makeDebouncedSave(1000, () => {
      void runCmd('dida_view_set', { view: viewRef.current }, { onError: () => {} });
    });
    debRef.current = deb;
    const onHide = () => {
      if (document.visibilityState === 'hidden') deb.flush();
    };
    document.addEventListener('visibilitychange', onHide);
    window.addEventListener('pagehide', onHide);
    return () => {
      document.removeEventListener('visibilitychange', onHide);
      window.removeEventListener('pagehide', onHide);
      deb.cancel();
      debRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (!hydratedRef.current) return;
    debRef.current?.schedule();
  }, [projectId, tab, mode, range, search, priority, tag, showCompleted]);

  // ---- 派生数据 ----
  const selectedProject = projects.find((p) => p.id === projectId) ?? null;
  const isNoteProject = selectedProject?.kind === 'NOTE';

  const smartProjects = useMemo(() => filterSmartProjects(projects), [projects]);

  /** 当前清单池：已完成页签取区间归档；笔记清单取笔记；其余取任务清单。 */
  const pool = useMemo(() => {
    if (tab === 'done') return completed;
    if (isNoteProject) return notes;
    if (projectId === '') {
      const smartIds = new Set(smartProjects.map((p) => p.id));
      return tasks.filter((t) => smartIds.has(t.project_id));
    }
    return tasks.filter((t) => t.project_id === projectId);
  }, [tab, isNoteProject, notes, tasks, completed, projectId, smartProjects]);

  // 未完成页签开启「显示已完成」时，把区间归档混入同一池，继续按优先级排、整体压暗。
  const mixedPool = useMemo(() => {
    if (tab === 'open' && showCompleted) return [...pool, ...completed];
    return pool;
  }, [tab, showCompleted, pool, completed]);

  const tags = useMemo(
    () => Array.from(new Set(mixedPool.flatMap((t) => t.tags))).sort(),
    [mixedPool],
  );

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return mixedPool.filter((task) => {
      if (priority !== '' && String(task.priority) !== priority) return false;
      if (tag !== 'all' && !task.tags.includes(tag)) return false;
      if (!q) return true;
      return [task.title, task.content ?? '', task.desc ?? '', ...task.tags, ...task.items.map((i) => i.title)]
        .join(' ')
        .toLowerCase()
        .includes(q);
    });
  }, [mixedPool, search, priority, tag]);

  const rows: DidaRow[] = useMemo(() => sortedFlatten(filtered), [filtered]);

  const selectorOptions = useMemo(
    () => [
      { value: '', label: '全部清单' },
      ...projects.map((p) => {
        const group = groups.find((g) => g.id === p.group_id)?.name;
        const prefix = group ? `${group} / ` : '';
        const note = p.kind === 'NOTE' ? '（笔记）' : '';
        return { value: p.id, label: `${prefix}${p.name}${note}` };
      }),
    ],
    [projects, groups],
  );

  // ---- 动作 ----
  const invalidate = useCallback(() => {
    qc.invalidateQueries({ queryKey: ['dida-snapshot'] });
  }, [qc]);

  const openEditor = (task: DidaTask | null, parentId?: string) => {
    setEditing(task);
    setChildParent(parentId);
    setEditorOpen(true);
  };

  const completeTask = async (task: DidaTask) => {
    const ok = await runCmd('dida_task_complete', {
      project_id: task.project_id,
      task_id: task.id,
    });
    if (ok === undefined) return;
    toast(`已完成「${task.title}」`);
    invalidate();
  };

  const reopenTask = async (task: DidaTask) => {
    const saved = await runCmd('dida_task_reopen', {
      project_id: task.project_id,
      task_id: task.id,
    });
    if (saved === undefined) return;
    toast(`已恢复「${task.title}」进行中`);
    invalidate();
  };

  /** 勾选清单子项：本地先改（可逆），回执失败再回滚。 */
  const toggleItem = async (task: DidaTask, index: number, done: boolean) => {
    const before = qc.getQueryData<DidaSnapshotLike>(['dida-snapshot']);
    const nextItems = task.items.map((item, i) =>
      i === index ? { ...item, status: done ? 1 : 0 } : item,
    );
    qc.setQueryData<DidaSnapshotLike>(['dida-snapshot'], (list) =>
      list
        ? {
            ...list,
            tasks: list.tasks.map((t) => (t.id === task.id ? { ...t, items: nextItems } : t)),
          }
        : list,
    );
    const saved = await runCmd('dida_task_save', {
      input: {
        id: task.id,
        title: task.title,
        project_id: task.project_id,
        content: task.content,
        desc: task.desc,
        start_date: task.start_date,
        due_date: task.due_date,
        is_all_day: task.is_all_day,
        time_zone: task.time_zone,
        priority: task.priority,
        reminders: task.reminders,
        repeat_flag: task.repeat_flag,
        tags: task.tags,
        items: nextItems,
        parent_id: task.parent_id,
        sort_order: task.sort_order,
        status: null,
      },
    });
    if (saved === undefined) {
      qc.setQueryData(['dida-snapshot'], before);
      return;
    }
    qc.setQueryData<DidaSnapshotLike>(['dida-snapshot'], (list) =>
      list
        ? {
            ...list,
            tasks: list.tasks.map((t) => (t.id === task.id ? saved : t)),
          }
        : list,
    );
  };

  const deleteTask = async (task: DidaTask) => {
    const children = pool.filter((t) => t.parent_id === task.id);
    const ok = await confirmAction({
      title: '删除任务',
      message:
        children.length > 0
          ? `「${task.title}」下还有 ${children.length} 个子任务。删除父任务不会自动删子任务，它们会变成顶层任务。确定删除？`
          : `确定删除「${task.title}」？滴答没有回收站接口，删除后可在提示条里撤销（按原字段重建）。`,
      danger: true,
      okText: '删除',
    });
    if (!ok) return;
    const result = await runCmd('dida_task_delete', { project_id: task.project_id, task_id: task.id });
    if (result === undefined) return;
    setUndo({ task, childIds: children.map((c) => c.id) });
    setSelected((set) => {
      const next = new Set(set);
      next.delete(task.id);
      return next;
    });
    invalidate();
    toast(`已删除「${task.title}」`);
  };

  const restore = async () => {
    if (!undo) return;
    const { task } = undo;
    const saved = await runCmd('dida_task_save', {
      input: {
        id: '',
        title: task.title,
        project_id: task.project_id,
        content: task.content,
        desc: task.desc,
        start_date: task.start_date,
        due_date: task.due_date,
        is_all_day: task.is_all_day,
        time_zone: task.time_zone,
        priority: task.priority,
        reminders: task.reminders,
        repeat_flag: task.repeat_flag,
        tags: task.tags,
        items: task.items,
        parent_id: task.parent_id || null,
        sort_order: task.sort_order,
        status: null,
      },
    });
    if (!saved) return;
    setUndo(null);
    invalidate();
    toast(`已重建「${saved.title}」（任务 id 已变，原子任务的父子关系需在客户端复核）`);
  };

  const selectedPairs = (): [string, string][] =>
    rows
      .filter((r) => selected.has(r.task.id))
      .map((r) => [r.task.project_id, r.task.id]);

  const bulkComplete = async () => {
    const pairs = selectedPairs();
    if (pairs.length === 0) return;
    if (pairs.length > 50) {
      toast('单次最多完成 50 条，请分批操作');
      return;
    }
    const count = await runCmd('dida_tasks_complete_many', { pairs });
    if (count === undefined) return;
    setSelected(new Set());
    invalidate();
    toast(`已完成 ${count} 条任务`);
  };

  const bulkMove = async () => {
    const pairs = selectedPairs();
    if (pairs.length === 0 || !moveTarget) return;
    const count = await runCmd('dida_tasks_move', { pairs, to_project_id: moveTarget });
    if (count === undefined) return;
    setSelected(new Set());
    setMoveTarget('');
    invalidate();
    toast(`已移动 ${count} 条任务`);
  };

  const bulkDelete = async () => {
    const pairs = selectedPairs();
    if (pairs.length === 0) return;
    const ok = await confirmAction({
      title: `删除 ${pairs.length} 条任务`,
      message: '滴答没有回收站接口，批量删除不提供撤销。确定继续？',
      danger: true,
      okText: '全部删除',
    });
    if (!ok) return;
    let done = 0;
    for (const [pid, tid] of pairs) {
      const r = await runCmd('dida_task_delete', { project_id: pid, task_id: tid });
      if (r !== undefined) done += 1;
    }
    setSelected(new Set());
    invalidate();
    toast(`已删除 ${done} / ${pairs.length} 条`);
  };

  const saveProject = (project: DidaProject) => {
    setProjectDialogOpen(false);
    setEditingProject(null);
    setProjectId(project.id);
    invalidate();
  };

  // ---- 未配置 / 加载中 / 出错 ----
  if (stateQ.isLoading) {
    return (
      <Section title="滴答清单">
        <SkeletonBlock rows={5} />
      </Section>
    );
  }
  if (stateQ.isError) {
    return (
      <Section title="滴答清单">
        <StateBlock
          kind="error"
          title="读不到滴答清单状态"
          detail="后端没有响应，先看「日志 → 运行日志」里的原因。"
          onRetry={() => void stateQ.refetch()}
        />
      </Section>
    );
  }
  if (!configured || showTokenGate) {
    return (
      <TokenGate
        reason={stateError}
        onSaved={() => {
          setShowTokenGate(false);
          void qc.invalidateQueries({ queryKey: ['dida-state'] });
        }}
      />
    );
  }

  const projectNames = new Map(projects.map((p) => [p.id, p.name]));
  const showQuadrant = tab === 'open' && mode === 'quadrant' && !isNoteProject;
  const openCount = pool.filter((t) => !isCompleted(t)).length;
  const overdueCount = pool.filter(
    (t) =>
      !isCompleted(t) &&
      t.due_date &&
      new Date(t.due_date.replace(/\+\d{4}$/, '+08:00')).getTime() < Date.now(),
  ).length;

  const clearFilters = () => {
    setSearch('');
    setPriority('');
    setTag('all');
  };
  const activeFilterCount =
    Number(Boolean(search.trim())) + Number(priority !== '') + Number(tag !== 'all');

  const quadrantGroups = QUADRANTS.map((q) => ({
    ...q,
    tasks: filtered
      .filter((t) => quadrantOf(t.priority) === q.key)
      .slice()
      .sort(compareTasks),
  }));

  return (
    <div className="flex flex-col gap-4">
      <Section
        title="任务"
        note={
          <span className="inline-flex flex-wrap items-center gap-2">
            <Tag tone="ok" dot className="rounded-full px-2.5">
              已配置
            </Tag>
            <span className="text-xs text-muted tabular-nums">
              {tab === 'open' ? `${openCount} 条未完成` : `${completed.length} 条已完成`}
              {tab === 'open' && overdueCount > 0 && ` · ${overdueCount} 条逾期`}
            </span>
          </span>
        }
        actions={
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Segmented
              label="任务状态"
              value={tab}
              onChange={(next: Tab) => {
                setTab(next);
                setSelected(new Set());
              }}
              options={[
                { value: 'open', label: '未完成', icon: ListTodo },
                { value: 'done', label: '已完成', icon: Archive },
              ]}
            />
            {tab === 'open' && !isNoteProject && (
              <Segmented
                label="任务视图"
                value={mode}
                onChange={setMode}
                options={[
                  { value: 'list', label: '列表', icon: List },
                  { value: 'quadrant', label: '四象限', icon: LayoutGrid },
                ]}
              />
            )}
            <span className="mx-0.5 h-5 w-px bg-line" aria-hidden />
            <Button
              size="sm"
              variant="ghost"
              className="h-8 w-8 px-0"
              aria-label="刷新数据"
              onClick={() => void snapshotQ.refetch()}
            >
              <RefreshCw size={16} />
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="h-8 w-8 px-0"
              aria-label="编辑当前清单"
              onClick={() => {
                setEditingProject(selectedProject);
                setProjectDialogOpen(true);
              }}
              disabled={!selectedProject}
            >
              <Pencil size={16} />
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="h-8 w-8 px-0"
              aria-label="新建清单"
              onClick={() => {
                setEditingProject(null);
                setProjectDialogOpen(true);
              }}
            >
              <Plus size={16} />
            </Button>
            {tab === 'open' && (
              <Button
                size="md"
                variant="primary"
                className="text-sm"
                onClick={() => openEditor(null)}
              >
                <Plus size={16} />
                新建任务
              </Button>
            )}
          </div>
        }
        flush
      >
        {stateError && (
          <div className="px-4 pt-4">
            <Notice tone="warn">
              {stateError}
              <Button
                size="sm"
                variant="soft"
                className="ml-2"
                onClick={() => setShowTokenGate(true)}
              >
                重新填写口令
              </Button>
            </Notice>
          </div>
        )}
        {errors.length > 0 && (
          <div className="flex flex-col gap-2 px-4 pt-4">
            {errors.map((err) => (
              <Notice key={err.partition} tone="warn">
                「{err.partition}」分区读取失败：{err.message}，其余数据照常显示。
              </Notice>
            ))}
          </div>
        )}

        {/* 指标卡把状态、逾期与筛选口径集中呈现，避免标题栏被小字说明挤满。 */}
        <div className="grid grid-cols-2 gap-3 px-4 pt-4 sm:grid-cols-4">
          <Metric
            label={tab === 'open' ? '待处理' : '区间完成'}
            value={tab === 'open' ? openCount : completed.length}
            hint={tab === 'open' ? '当前清单未完成' : '按完成时间归档'}
          />
          <Metric
            label="逾期"
            value={overdueCount}
            hint="按截止时间判断"
            tone={overdueCount > 0 ? 'bad' : 'default'}
          />
          <Metric label="当前显示" value={rows.length} hint={`匹配 ${filtered.length} 条`} />
          <Metric label="筛选条件" value={activeFilterCount} hint="搜索 / 优先级 / 标签" />
        </div>

        <div className="flex flex-wrap items-end gap-3 border-b border-line bg-bg/40 px-4 py-3">
          <Field
            label="清单"
            htmlFor="dida-project-picker"
            className="min-w-[180px] flex-1 sm:max-w-xs"
          >
            <Picker
              id="dida-project-picker"
              label="清单"
              className="w-full max-w-none"
              value={projectId}
              onValueChange={(next) => {
                setProjectId(next);
                setSelected(new Set());
              }}
              options={selectorOptions}
            />
          </Field>
          {tab === 'done' && (
            <Field
              label="完成时间"
              htmlFor="dida-range"
              className="min-w-[132px] flex-1 sm:max-w-[180px]"
            >
              <Picker
                id="dida-range"
                label="完成时间区间"
                className="w-full max-w-none"
                value={range}
                onValueChange={setRange}
                options={RANGES}
              />
            </Field>
          )}
          <Field
            label="搜索"
            htmlFor="dida-search"
            className="min-w-[200px] flex-1 sm:max-w-sm"
          >
            <Input
              id="dida-search"
              className="w-full"
              value={search}
              aria-label="搜索任务"
              placeholder="标题 / 备注 / 标签 / 子项"
              onChange={(event) => setSearch(event.target.value)}
            />
          </Field>
          <Field
            label="优先级"
            htmlFor="dida-priority-filter"
            className="min-w-[104px] flex-1 sm:max-w-[140px]"
          >
            <Picker
              id="dida-priority-filter"
              label="按优先级筛选"
              className="w-full max-w-none"
              value={priority}
              onValueChange={setPriority}
              options={[
                { value: '', label: '全部' },
                { value: '5', label: '高' },
                { value: '3', label: '中' },
                { value: '1', label: '低' },
                { value: '0', label: '无' },
              ]}
            />
          </Field>
          {tags.length > 0 && (
            <Field
              label="标签"
              htmlFor="dida-tag-filter"
              className="min-w-[112px] flex-1 sm:max-w-[160px]"
            >
              <Picker
                id="dida-tag-filter"
                label="按标签筛选"
                className="w-full max-w-none"
                value={tag}
                onValueChange={setTag}
                options={[
                  { value: 'all', label: '全部标签' },
                  ...tags.map((t) => ({ value: t, label: t })),
                ]}
              />
            </Field>
          )}
          {activeFilterCount > 0 && (
            <Button
              size="sm"
              variant="ghost"
              className="h-8 px-3 text-sm"
              onClick={clearFilters}
            >
              清除筛选
            </Button>
          )}
          <div className="ml-auto flex items-center gap-3">
            <Switch
              checked={showCompleted}
              onCheckedChange={setShowCompleted}
              label="显示已完成"
              size="sm"
            />
          </div>
        </div>

        {undo && (
          <div className="border-b border-line px-4 py-3">
            <Notice tone="warn">
              已删除「{undo.task.title}」。
              <Button size="sm" variant="soft" className="ml-2" onClick={() => void restore()}>
                撤销（按原字段重建）
              </Button>
              <Button size="sm" variant="ghost" className="ml-1" onClick={() => setUndo(null)}>
                忽略
              </Button>
            </Notice>
          </div>
        )}

        {selected.size > 0 && (
          <div className="flex flex-wrap items-center gap-2 border-b border-line bg-accent-soft/40 px-4 py-3">
            <span className="inline-flex items-center rounded-full bg-card px-2.5 py-1 text-xs font-medium text-accent-strong tabular-nums shadow-card">
              已选 {selected.size} 条
            </span>
            {tab === 'open' && (
              <>
                <Button
                  size="sm"
                  variant="soft"
                  className="text-sm"
                  onClick={() => void bulkComplete()}
                >
                  <CheckCheck size={16} />
                  批量完成
                </Button>
                <Picker
                  label="移动到清单"
                  className="w-36"
                  value={moveTarget}
                  onValueChange={setMoveTarget}
                  placeholder="移动到…"
                  options={projects
                    .filter((p) => !p.closed)
                    .map((p) => ({ value: p.id, label: p.name }))}
                />
                {moveTarget && (
                  <Button
                    size="sm"
                    variant="soft"
                    className="text-sm"
                    onClick={() => void bulkMove()}
                  >
                    <FolderInput size={16} />
                    确认移动
                  </Button>
                )}
              </>
            )}
            <Button
              size="sm"
              variant="danger"
              className="text-sm"
              onClick={() => void bulkDelete()}
            >
              <Trash2 size={16} />
              批量删除
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="h-8 w-8 px-0"
              aria-label="取消选择"
              onClick={() => setSelected(new Set())}
            >
              <X size={16} />
            </Button>
          </div>
        )}

        {snapshotQ.isError ? (
          <div className="p-4">
            <StateBlock
              kind="error"
              title="读不到滴答数据"
              detail="先确认口令仍有效，再重试；平台拒绝的原因见「日志 → 执行动作」。"
              onRetry={() => void snapshotQ.refetch()}
            />
          </div>
        ) : showQuadrant ? (
          <div className="grid gap-4 p-4 sm:grid-cols-2">
            {quadrantGroups.map((q) => (
              <div key={q.key} className={`flex flex-col rounded-lg border border-line ${q.soft}`}>
                <header className="flex items-center gap-2 border-b border-line px-4 py-3">
                  <span className={`h-2.5 w-2.5 rounded-full ${q.bar}`} aria-hidden />
                  <span className="text-sm font-semibold text-fg">{q.key}</span>
                  <span className="text-xs text-muted">{q.title}</span>
                  <span className="ml-auto rounded-full bg-card px-2 py-0.5 text-xs text-fg2 tabular-nums shadow-card">
                    {q.tasks.length}
                  </span>
                </header>
                <div className="flex min-h-24 flex-col gap-2 p-3">
                  {q.tasks.length === 0 ? (
                    <p className="px-2 py-4 text-center text-xs text-muted">没有任务</p>
                  ) : (
                    q.tasks.map((task) => (
                      <div
                        key={task.id}
                        role="button"
                        tabIndex={0}
                        onClick={() => openEditor(task)}
                        onKeyDown={(event) => {
                          if (event.key === 'Enter' || event.key === ' ') {
                            event.preventDefault();
                            openEditor(task);
                          }
                        }}
                        className="flex cursor-pointer items-center gap-2 rounded-lg border border-line bg-card px-2.5 py-2 transition-colors duration-[var(--dur-1)] hover:border-line-strong"
                      >
                        <Checkbox
                          checked={isCompleted(task)}
                          aria-label={`${isCompleted(task) ? '恢复' : '完成'}「${task.title}」`}
                          onChange={() =>
                            isCompleted(task) ? void reopenTask(task) : void completeTask(task)
                          }
                          onClick={(event) => event.stopPropagation()}
                        />
                        <div className="min-w-0 flex-1">
                          <span className="block truncate text-sm text-fg">{task.title}</span>
                          <span className="block truncate text-xs text-muted">
                            {projectNames.get(task.project_id) ?? task.project_id}
                            {formatDueInZone(
                              task.due_date,
                              task.is_all_day,
                              isCompleted(task),
                              task.time_zone,
                            )
                              ? ` · ${formatDueInZone(task.due_date, task.is_all_day, isCompleted(task), task.time_zone)?.text}`
                              : ''}
                          </span>
                        </div>
                        <Tag
                          tone={PRIORITY_TAG_TONE[task.priority] ?? 'muted'}
                          className="rounded-full px-2.5"
                        >
                          {task.priority === 0 ? '无' : String(task.priority)}
                        </Tag>
                      </div>
                    ))
                  )}
                </div>
              </div>
            ))}
          </div>
        ) : (
          <div className="m-4 overflow-hidden rounded-lg border border-line bg-card">
            <DataTable<DidaRow>
              columns={didaColumns({
              projectNames: projectId === '' ? projectNames : undefined,
              onToggleItem:
                tab === 'open' ? (t, i, d) => void toggleItem(t, i, d) : undefined,
            })}
            rows={rows}
            rowKey={(row) => row.task.id}
            loading={snapshotQ.isLoading}
            skeletonRows={6}
            stickyHead
            rowClassName={(row) =>
              [
                isCompleted(row.task) ? 'opacity-60' : '',
                ROW_PRIORITY_BG[row.task.priority] ?? '',
              ]
                .filter(Boolean)
                .join(' ')
            }
            lead={{
              width: 32,
              cell: (row) => (
                <Checkbox
                  checked={selected.has(row.task.id)}
                  aria-label={`选择「${row.task.title}」`}
                  onChange={(event) =>
                    setSelected((set) => {
                      const next = new Set(set);
                      if (event.target.checked) next.add(row.task.id);
                      else next.delete(row.task.id);
                      return next;
                    })
                  }
                />
              ),
            }}
            trail={didaTrail(
              (task) => void completeTask(task),
              (task) => openEditor(task),
              (task) => void deleteTask(task),
              tab === 'open' ? (task) => openEditor(null, task.id) : undefined,
              (task) => void reopenTask(task),
            )}
            empty={
              <StateBlock
                kind="empty"
                title={
                  mixedPool.length === 0
                    ? tab === 'done'
                      ? '这个区间里没有已完成任务'
                      : '没有未完成任务'
                    : '没有匹配的任务'
                }
                detail={
                  mixedPool.length === 0
                    ? '换一个更长的时间区间，或先在滴答里写几条任务。'
                    : '当前筛选把任务挡住了，不是任务丢了。'
                }
                action={
                  mixedPool.length > 0 && filtered.length === 0 ? (
                    <Button size="sm" variant="soft" onClick={clearFilters}>
                      清除筛选
                    </Button>
                  ) : undefined
                }
              />
            }
            />
          </div>
        )}

        {rows.length > 0 && (
          <div className="flex items-center gap-3 border-t border-line px-4 py-2.5">
            <Checkbox
              checked={rows.length > 0 && rows.every((r) => selected.has(r.task.id))}
              aria-label="全选当前列表"
              onChange={(event) =>
                setSelected(event.target.checked ? new Set(rows.map((r) => r.task.id)) : new Set())
              }
            />
            <span className="text-xs text-fg2">全选当前列表</span>
            <span className="flex-1" />
            <span className="text-xs text-muted tabular-nums">
              显示 {rows.length} / 匹配 {filtered.length}
            </span>
            <span className="text-xs text-muted">子项可直接勾选</span>
          </div>
        )}
      </Section>

      <TaskEditor
        open={editorOpen}
        task={editing}
        projects={projects}
        tasks={pool}
        defaultProjectId={editing?.project_id || projectId || projects[0]?.id || ''}
        defaultParentId={childParent}
        onClose={() => {
          setEditorOpen(false);
          setChildParent(undefined);
        }}
        onSaved={() => {
          setEditorOpen(false);
          setChildParent(undefined);
          invalidate();
        }}
      />

      <ProjectDialog
        open={projectDialogOpen}
        editing={editingProject}
        options={optionsQ.data ?? null}
        groups={groups}
        onClose={() => {
          setProjectDialogOpen(false);
          setEditingProject(null);
        }}
        onSaved={saveProject}
      />
    </div>
  );
}

/** 四象限卡片里的优先级标签语气。 */
const PRIORITY_TAG_TONE: Record<number, 'bad' | 'warn' | 'accent' | 'muted'> = {
  5: 'bad',
  3: 'warn',
  1: 'accent',
  0: 'muted',
};

type DidaSnapshotLike = {
  configured: boolean;
  projects: DidaProject[];
  groups: unknown[];
  tasks: DidaTask[];
  notes: DidaTask[];
  completed: DidaTask[];
  errors: unknown[];
};

/** 未配置：填 API 口令。校验通过才落库，无效口令不占「已配置」位。 */
function TokenGate({ onSaved, reason }: { onSaved: () => void; reason?: string | null }) {
  const [token, setToken] = useState('');
  const [saving, setSaving] = useState(false);
  const save = async () => {
    if (!token.trim()) {
      toast('请填写 API 口令');
      return;
    }
    setSaving(true);
    const next = await runCmd('dida_token_set', { token: token.trim() });
    setSaving(false);
    if (!next) return;
    setToken('');
    onSaved();
    toast('已连接滴答清单');
  };
  return (
    <Section title="连接滴答清单">
      <div className="flex flex-col gap-3">
        {reason && <Notice tone="warn">{reason}</Notice>}
        <StateBlock
          kind="empty"
          title="还没有连接滴答清单"
          detail="在滴答清单网页版 → 头像 → 设置 → 账户与安全 → API 口令 生成一串口令，粘贴到下面。口令只经本机加密保存，不进日志。"
        />
        <Field label="API 口令" htmlFor="dida-token">
          <Input
            id="dida-token"
            type="password"
            value={token}
            autoComplete="off"
            placeholder="粘贴滴答清单 API 口令"
            onChange={(event) => setToken(event.target.value)}
          />
        </Field>
        <div>
          <Button variant="primary" loading={saving} onClick={() => void save()}>
            保存并连接
          </Button>
        </div>
      </div>
    </Section>
  );
}

/** 分段控件：同一组模式只允许一个选中项，选中态用白底小阴影从灰底胶囊里抬起来。 */
function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string; icon?: LucideIcon }[];
  onChange: (next: T) => void;
}) {
  return (
    <div
      role="group"
      aria-label={label}
      className="inline-flex items-center gap-1 rounded-full bg-bg/60 p-1"
    >
      {options.map((option) => {
        const active = option.value === value;
        const Icon = option.icon;
        return (
          <Button
            key={option.value}
            type="button"
            size="sm"
            variant="ghost"
            aria-pressed={active}
            onClick={() => onChange(option.value)}
            className={cn(
              'h-6 rounded-full px-2.5 text-sm',
              active &&
                'bg-card text-fg shadow-[0_1px_2px_rgba(15,23,42,.08)] enabled:hover:bg-card',
            )}
          >
            {Icon && <Icon size={16} aria-hidden />}
            {option.label}
          </Button>
        );
      })}
    </div>
  );
}

/** 指标卡：数字统一 20px/600/tabular-nums，语义只在小圆点与语气色上出现。 */
function Metric({
  label,
  value,
  hint,
  tone = 'default',
}: {
  label: string;
  value: number;
  hint?: string;
  tone?: 'default' | 'bad';
}) {
  return (
    <div className="rounded-lg bg-bg/60 px-3 py-2.5">
      <div className="flex items-center gap-2">
        <span className="text-xs text-muted">{label}</span>
        {tone === 'bad' && value > 0 && (
          <span aria-hidden className="h-1.5 w-1.5 rounded-full bg-bad" />
        )}
      </div>
      <div
        className={cn(
          'mt-1 text-xl font-semibold tabular-nums',
          tone === 'bad' && value > 0 ? 'text-bad-strong' : 'text-fg',
        )}
      >
        {value}
      </div>
      {hint && <div className="mt-0.5 text-xs text-muted">{hint}</div>}
    </div>
  );
}
