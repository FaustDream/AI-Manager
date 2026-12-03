// 会话列表的共享主体：活跃页与「已归档会话」页唯一的实现。
// mode 只决定：状态口径、批量按钮集合与几个专属控件。
//
// 会话管理设计（docs/session-management-design.md）：置顶 / 本地改名 / 标签 /
// 正文全文搜索 / 已隐藏视图 / 右键菜单 / 导出 / 未命名治理，全部落在这里。
//
// 列表只有一份：所有平台、所有账号的会话合在一起（不按平台拆标签页，也不显示
// 账号）。要看某一维度的子集，用筛选条的平台 / 状态 / 项目下拉；分组只改摆放。
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  ArrowRight,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  RefreshCw,
  Search,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Checkbox, Input, SkeletonRows, StateBlock } from '@/components/ui/form';
import { Hint, Notice, Picker, Tooltip } from '@/components/ui';
// 会话页专属样式（活跃 / 归档共用），作用域前缀 ss-，不影响其他页签
import './sessions.css';
import { DataTable, LoadMore, type RowActivateEvent } from '@/components/ui/table';
import { toast } from '@/components/ui/toast';
import { usePersistedChoice, usePersistedSet } from '@/lib/ui-state';
import { onFocusSession, takePreset } from '@/lib/nav';
import type { Facets, Filter, Preview, SessionRow } from '@/lib/types';
import { groupRows, type GroupMode } from './grouping';
import { ARCHIVED_COLUMNS, PAGE_SIZE, SESSION_COLUMNS, rowKey } from './model';
import { CopyAllButton, PreviewBody } from './preview';
import { ContextMenu, type MenuItem } from './actions-menu';
import { RenameDialog, SuggestTitlesDialog, TagsDialog, fetchSuggestions } from './dialogs';

/** 分组档位。归档列表整表都是归档件，按状态分组没有意义，所以少一档。 */
const ACTIVE_GROUPS: readonly GroupMode[] = ['none', 'source', 'project', 'state'];
const ARCHIVE_GROUPS: readonly GroupMode[] = ['none', 'source', 'project'];

/** 自动归档档位：关闭 + 四档。0 = 关闭，后端只认这几个值。 */
const RETENTION_CHOICES = [
  { days: 0, label: '关闭' },
  { days: 3, label: '3 天' },
  { days: 7, label: '7 天' },
  { days: 15, label: '15 天' },
  { days: 30, label: '30 天' },
];
/** 活跃列表里可以直接彻底删除的状态（可见会话必须先归档）。
 *  孤儿是父会话已消失的内部会话，客户端里点不到，只能在这里清理。 */
const PURGEABLE = new Set(['deleted', 'cloud', 'old_account', 'orphan']);

export type SessionsMode = 'active' | 'archived';

export function SessionListPage({ mode }: { mode: SessionsMode }) {
  const qc = useQueryClient();
  const archived = mode === 'archived';

  const [filter, setFilter] = useState<Filter>(() => ({
    source: null,
    project: null,
    state: archived ? 'archived' : null,
    q: null,
    origin: null,
    unnamed: false,
    pinned: false,
    hidden: false,
    body: null,
    tags: [],
    sort: 'last_at',
    ...takePreset<Partial<Filter>>('sessions'),
    // 账号维度已从会话页撤掉（不再显示账号数据）：账号中心下钻即使带了也不生效
    account: null,
  }));
  // 搜索框的草稿与后端筛选分离：输入防抖 250ms 才落到 filter，避免每键一查
  const [searchDraft, setSearchDraft] = useState(filter.q ?? filter.body ?? '');
  const [bodyMode, setBodyMode] = useState(false);
  // 活跃列表的选中与分组；分组选择跨重启保持
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [group, setGroup] = usePersistedChoice<GroupMode>(
    archived ? 'sessions.archive.group' : 'sessions.active.group',
    'none',
    archived ? ARCHIVE_GROUPS : ACTIVE_GROUPS,
  );
  const [collapsed, setCollapsed] = usePersistedSet(
    archived ? 'sessions.archive.groups' : 'sessions.active.groups',
  );
  const [selected, setSelected] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; row: SessionRow } | null>(null);
  const [renameTarget, setRenameTarget] = useState<SessionRow | null>(null);
  const [tagsTarget, setTagsTarget] = useState<SessionRow | null>(null);
  const [suggestItems, setSuggestItems] = useState<Awaited<ReturnType<typeof fetchSuggestions>>>(null);

  const searchRef = useRef<HTMLInputElement | null>(null);

  const facets = useQuery<Facets>({
    queryKey: ['facets'],
    queryFn: () => queryCmd('session_facets'),
  });

  // 平台 / 项目的可选项要跟当前列表口径走：归档页列的是「只剩归档件」的平台，
  // 活跃页列的是活跃口径（后端分两套统计，前端只挑一套）。
  const platformOptions = (archived ? facets.data?.archived_sources : facets.data?.sources) ?? [];
  const projectOptions = (archived ? facets.data?.archived_projects : facets.data?.projects) ?? [];

  const filterKey = JSON.stringify(filter);
  const listQuery = useInfiniteQuery({
    queryKey: ['sessions', 'page', filterKey],
    queryFn: ({ pageParam }) =>
      queryCmd('session_page', { cursor: pageParam, limit: PAGE_SIZE, filter }),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  });
  const items = listQuery.data?.pages.flatMap((page) => page.items) ?? [];

  useEffect(() => {
    setChecked(new Set());
    setSelected(null);
  }, [filterKey]);

  const sentinel = useRef<HTMLDivElement | null>(null);
  const { fetchNextPage, hasNextPage, isFetchingNextPage } = listQuery;
  useEffect(() => {
    const node = sentinel.current;
    if (!node) return;
    const io = new IntersectionObserver((entries) => {
      if (entries[0].isIntersecting && hasNextPage && !isFetchingNextPage) {
        void fetchNextPage();
      }
    });
    io.observe(node);
    return () => io.disconnect();
  }, [fetchNextPage, hasNextPage, isFetchingNextPage]);

  // 搜索防抖：输入停止 250ms 才进 filter，避免每敲一个键就打一次后端分页
  useEffect(() => {
    const timer = window.setTimeout(() => {
      const value = searchDraft.trim() || null;
      setFilter((f) => (bodyMode ? { ...f, body: value, q: null } : { ...f, q: value, body: null }));
    }, 250);
    return () => window.clearTimeout(timer);
  }, [searchDraft, bodyMode]);

  // 命令面板「定位会话」：选中并打开预览（行不在当前筛选里也能预览）
  useEffect(
    () =>
      onFocusSession((key) => {
        setSelected(key);
      }),
    [],
  );

  // 键盘：Ctrl / Cmd+F 聚焦搜索框；↑ / ↓ 在已加载的行间移动预览选中
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        searchRef.current?.focus();
        return;
      }
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const target = event.target as HTMLElement | null;
      if (target && ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName)) return;
      if (items.length === 0) return;
      event.preventDefault();
      const at = selected ? items.findIndex((r) => rowKey(r) === selected) : -1;
      const next = event.key === 'ArrowDown' ? Math.min(at + 1, items.length - 1) : Math.max(at - 1, 0);
      setSelected(rowKey(items[next]));
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [items, selected]);

  const preview = useQuery<Preview>({
    queryKey: ['preview', selected],
    queryFn: () => queryCmd('session_preview', { key: selected! }),
    enabled: !!selected,
  });

  // 自动归档档位存在后端 kv 里：换机器/重启都跟着走，不落 localStorage（仅活跃页）
  const retention = useQuery<number>({
    queryKey: ['retention'],
    queryFn: () => queryCmd('session_retention'),
    enabled: !archived,
  });

  const { busy, run: runBusy } = useBusy();

  const refresh = () => {
    qc.invalidateQueries({ queryKey: ['facets'] });
    qc.invalidateQueries({ queryKey: ['sessions'] });
    qc.invalidateQueries({ queryKey: ['session-stats'] });
  };

  const toggle = (set: Set<string>, apply: (next: Set<string>) => void, key: string) => {
    const next = new Set(set);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    apply(next);
  };

  // 行点击：Ctrl / Cmd + 点击 = 切换该行选中（多选），普通点击 = 打开预览。
  // 两种交互共用一个选择集：全选后再 Ctrl 点掉某行就是「减选」。
  const rowClick = (row: SessionRow, event: RowActivateEvent) => {
    if (event.ctrlKey || event.metaKey) {
      toggle(checked, setChecked, rowKey(row));
      return;
    }
    setSelected(rowKey(row));
  };

  const checkedRows = items.filter((row) => checked.has(rowKey(row)));
  const visibleChecked = checkedRows.filter((row) => row.state === 'visible');
  const specialChecked = checkedRows.filter((row) => PURGEABLE.has(row.state));
  const hasSel = checked.size > 0;

  const pageKeys = items.map(rowKey);
  const allOnPage = pageKeys.length > 0 && pageKeys.every((key) => checked.has(key));
  const someOnPage = !allOnPage && pageKeys.some((key) => checked.has(key));
  const headRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (headRef.current) headRef.current.indeterminate = someOnPage;
  }, [someOnPage]);

  const togglePage = () => {
    setChecked((prev) => {
      const next = new Set(prev);
      for (const key of pageKeys) {
        if (allOnPage) next.delete(key);
        else next.add(key);
      }
      return next;
    });
  };

  /** 一键全选：按当前筛选选中全部（不只是已加载的这页）。 */
  const selectAllMatching = async () => {
    const keys = await runCmd('session_keys', { filter });
    if (keys === undefined) return;
    setChecked(new Set(keys));
    toast(`已选中 ${keys.length} 条`);
  };

  // ------------------------------------------------------------- 批量动作

  const archiveSelected = (on: boolean) =>
    runBusy(on ? 'archive' : 'unarchive', async () => {
      const keys = checkedRows.map(rowKey);
      if (keys.length === 0) return;
      if (on && visibleChecked.length === 0) {
        toast('只有「可见」状态的会话可以归档；特殊状态请用「彻底删除」');
        return;
      }
      const count = await runCmd('session_archive', { keys, on });
      if (count === undefined) return;
      toast(on ? `已归档 ${count} 条会话` : `已取消归档 ${count} 条会话，已回到活跃列表`);
      setChecked(new Set());
      setSelected(null);
      refresh();
    });

  const purgeSelected = () =>
    runBusy('purge', async () => {
      const keys = (specialChecked.length > 0 ? specialChecked : checkedRows).map(rowKey);
      if (keys.length === 0) return;
      const clients = await queryCmd('session_running_clients', { keys }).catch(
        () => [] as string[],
      );
      const ok = await confirmAction({
        title: '彻底删除会话',
        message:
          `彻底删除选中的 ${keys.length} 条会话？\n\n` +
          '会从对应客户端真正删掉数据，不可恢复。' +
          (clients.length ? `\n\n需要先临时关闭：${clients.join('、')}（删完自动重启）` : ''),
        danger: true,
      });
      if (!ok) return;
      if ((await runCmd('session_purge', { keys })) === undefined) return;
      setChecked(new Set());
      setSelected(null);
    });

  const hideSelected = (on: boolean) =>
    runBusy('hide', async () => {
      const keys = checkedRows.map(rowKey);
      if (keys.length === 0) return;
      if (on) {
        const ok = await confirmAction({
          title: '本地隐藏会话',
          message:
            `隐藏选中的 ${keys.length} 条会话？\n\n` +
            '隐藏只影响本工具的列表，客户端不受影响；「已隐藏」视图里可以随时恢复。',
        });
        if (!ok) return;
      }
      const count = await runCmd('session_hide', { keys, on });
      if (count === undefined) return;
      toast(on ? `已隐藏 ${count} 条会话` : `已取消隐藏 ${count} 条会话`);
      setChecked(new Set());
      setSelected(null);
      refresh();
    });

  const pinSelected = (on: boolean) =>
    runBusy('pin', async () => {
      const keys = checkedRows.map(rowKey);
      if (keys.length === 0) return;
      const count = await runCmd('session_pin', { keys, on });
      if (count === undefined) return;
      toast(on ? `已置顶 ${count} 条会话` : `已取消置顶 ${count} 条会话`);
      refresh();
    });

  const pinRow = (row: SessionRow, on: boolean) =>
    void runCmd('session_pin', { keys: [rowKey(row)], on }).then((count) => {
      if (count === undefined) return;
      refresh();
    });

  const exportSelected = (format: 'markdown' | 'json') =>
    runBusy('export', async () => {
      const keys = (checkedRows.length > 0 ? checkedRows : selected ? items.filter((r) => rowKey(r) === selected) : []).map(rowKey);
      if (keys.length === 0) {
        toast('先勾选要导出的会话（Ctrl / Cmd + 点击行可多选）');
        return;
      }
      const report = await runCmd('session_export', { keys, format });
      if (report === undefined) return;
      toast(
        `已导出 ${report.sessions} 条会话（${report.messages} 条消息）\n${report.path}`,
        6000,
      );
    });

  const scan = () =>
    runBusy('scan', async () => {
      const report = await runCmd('session_scan');
      if (report === undefined) return;
      // 来源错误由全局事件桥统一提示（并做去重），这里只报扫描结果
      toast(`扫描完成：写入 ${report.rows} 条`);
      refresh();
    });

  // 未命名治理：按当前（未命名）筛选取 keys，向后端要标题建议
  const openSuggestTitles = () =>
    runBusy('suggest', async () => {
      const keys = await runCmd('session_keys', { filter: { ...filter, unnamed: true } });
      if (keys === undefined || keys.length === 0) {
        toast('当前筛选下没有未命名会话');
        return;
      }
      const capped = keys.slice(0, 50);
      const suggestions = await fetchSuggestions(capped);
      if (suggestions === null) return;
      // 建议里带上客户端原标题（行在当前列表里才找得到；找不到显示会话 id 尾段）
      const withCurrent = suggestions.map((item) => {
        const row = items.find((r) => rowKey(r) === item.key);
        return {
          ...item,
          current: row?.title ?? `…${item.key.split('|').pop()?.slice(-8) ?? ''}`,
        };
      });
      setSuggestItems(withCurrent);
    });

  // ------------------------------------------------------------- 右键菜单

  const menuItemsFor = (row: SessionRow): MenuItem[] => {
    // 右键的行已在选中集里 = 动作作用于整批；否则只作用于这一行
    const inBatch = checked.has(rowKey(row));
    const targets = inBatch ? checkedRows : [row];
    const keys = targets.map(rowKey);
    const isArchivedRow = row.state === 'archived';
    return [
      {
        label: '打开预览',
        onSelect: () => setSelected(rowKey(row)),
      },
      ...(archived
        ? []
        : [
            {
              label: row.pinned ? '取消置顶' : '置顶',
              onSelect: () => pinRow(row, !row.pinned),
            },
          ]),
      {
        label: '重命名…',
        onSelect: () => setRenameTarget(row),
      },
      {
        label: '设置标签…',
        onSelect: () => setTagsTarget(row),
      },
      ...(isArchivedRow
        ? [
            {
              label: '取消归档',
              onSelect: () =>
                void runCmd('session_archive', { keys, on: false }).then((count) => {
                  if (count === undefined) return;
                  toast(`已取消归档 ${count} 条会话，已回到活跃列表`);
                  setChecked(new Set());
                  refresh();
                }),
            },
          ]
        : [
            {
              label: '归档',
              disabled: row.state !== 'visible',
              hint: row.state !== 'visible' ? '只有可见会话能归档' : undefined,
              onSelect: () => {
                void runCmd('session_archive', { keys, on: true }).then((count) => {
                  if (count === undefined) return;
                  toast(`已归档 ${count} 条会话`);
                  setChecked(new Set());
                  refresh();
                });
              },
            },
          ]),
      ...(archived
        ? []
        : [
            {
              // filter.hidden 视图里所有行都是隐藏态，菜单方向随之翻转
              label: filter.hidden ? '取消隐藏' : '隐藏',
              onSelect: () => void runCmd('session_hide', { keys, on: !filter.hidden }).then((count) => {
                if (count === undefined) return;
                toast(filter.hidden ? '已取消隐藏' : '已隐藏（在「已隐藏」chip 里找回）');
                setChecked(new Set());
                refresh();
              }),
            },
          ]),
      {
        label: '复制标题',
        onSelect: () => {
          void navigator.clipboard.writeText(row.title || row.session_id);
          toast('标题已复制');
        },
      },
      {
        label: '导出 Markdown',
        onSelect: () => void runCmd('session_export', { keys, format: 'markdown' }).then((report) => {
          if (report) toast(`已导出：${report.path}`, 6000);
        }),
      },
      {
        label: '导出 JSON',
        onSelect: () => void runCmd('session_export', { keys, format: 'json' }).then((report) => {
          if (report) toast(`已导出：${report.path}`, 6000);
        }),
      },
      {
        label: '打开正文所在文件夹',
        onSelect: () =>
          void runCmd('session_open_body', { key: rowKey(row) }).then((opened) => {
            if (opened === undefined) return;
            if (!opened) toast('该来源的正文在客户端数据库里，没有可直接打开的文件');
          }),
      },
      {
        label: '打开客户端',
        onSelect: () =>
          void runCmd('session_open_client', { key: rowKey(row) }).then((opened) => {
            if (opened === undefined) return;
            if (!opened) toast('该来源没有可启动的独立客户端');
          }),
      },
      {
        label: '彻底删除',
        danger: true,
        disabled: row.state === 'visible' && !archived,
        hint: row.state === 'visible' && !archived ? '先归档才能彻底删除' : undefined,
        onSelect: () => {
          void (async () => {
            const clients = await queryCmd('session_running_clients', { keys }).catch(
              () => [] as string[],
            );
            const ok = await confirmAction({
              title: '彻底删除会话',
              message:
                `彻底删除选中的 ${keys.length} 条会话？\n\n` +
                '会从对应客户端真正删掉数据，不可恢复。' +
                (clients.length ? `\n\n需要先临时关闭：${clients.join('、')}（删完自动重启）` : ''),
              danger: true,
            });
            if (!ok) return;
            if ((await runCmd('session_purge', { keys })) === undefined) return;
            setChecked(new Set());
            setSelected(null);
            refresh();
          })();
        },
      },
    ];
  };

  // ------------------------------------------------------------- 分组

  const groups = useMemo(() => groupRows(items, group), [items, group]);

  // 分组时把被分组的那一列藏掉：信息已经在组头上，不必每行再重复一遍。
  // 归档列表整表都是归档件，列定义里本来就没有「状态」列。
  const columns = (archived ? ARCHIVED_COLUMNS : SESSION_COLUMNS).filter(
    (column) => column.key !== group,
  );

  const total = listQuery.data?.pages[0]?.total ?? 0;
  const facetsData = facets.data;
  const hasActiveFilters =
    filter.source !== null ||
    filter.project !== null ||
    filter.q !== null ||
    filter.body !== null ||
    filter.unnamed ||
    filter.pinned ||
    filter.hidden ||
    (filter.tags?.length ?? 0) > 0;

  return (
    <div className="ss-page stagger flex h-full flex-col overflow-auto">
      <div className={selected ? 'flex min-h-0 flex-1 flex-col gap-4 lg:flex-row' : 'flex flex-col gap-4'}>
        {/* ---------------------------------------------------------- 列表区 */}
        <section className={selected ? 'flex min-h-0 min-w-0 flex-1 flex-col gap-4' : 'flex min-h-0 flex-col gap-4'}>
          {/* 页头：标题 / 大数指标 / 一句定位 / 一个跨页动作 */}
          <div className="ss-header">
            <h2 className="ss-title">{archived ? '已归档会话' : '活跃会话'}</h2>
            <span className="ss-stat">
              <strong className="tabular-nums">{total}</strong> 条会话
            </span>
            <span className="ss-subtle">
              {archived ? '本地标记 · 取消归档即回到活跃列表' : '跨平台会话库 · 按最近活动排序'}
            </span>
            <span className="flex-1" />
            {!archived && facetsData && (
              <Tooltip content="归档只写本地标记，取消归档可恢复">
                <Button size="sm" variant="soft" onClick={() => navigateArchive()}>
                  已归档 {archiveCount(facetsData)}
                  <ArrowRight size={16} aria-hidden />
                </Button>
              </Tooltip>
            )}
            {archived && (
              <Button
                size="sm"
                variant="soft"
                onClick={() => window.dispatchEvent(new CustomEvent('aim:navigate', { detail: 'sessions' }))}
              >
                <ArrowLeft size={16} aria-hidden />
                回活跃列表
              </Button>
            )}
          </div>

          {/* 工具条：第一行是搜索 / 快筛 / 重新扫描，第二行才是维度与视图设置。
              一行只有一个主操作，避免把十个同重量控件摊在同一层。 */}
          <div className="ss-toolbar ss-card">
            <div className="ss-toolbar-main">
              <label className="ss-field">
                平台
                <Picker
                  label="平台"
                  value={filter.source ?? 'all'}
                  onValueChange={(next) => setFilter((f) => ({ ...f, source: next === 'all' ? null : next }))}
                  options={[
                    { value: 'all', label: '全部' },
                    ...platformOptions.map((s) => ({ value: s.value, label: `${s.label}（${s.count}）` })),
                  ]}
                />
              </label>
              {!archived && (
                <label className="ss-field">
                  状态
                  <Picker
                    label="状态"
                    value={filter.state ?? 'all'}
                    onValueChange={(next) => setFilter((f) => ({ ...f, state: next === 'all' ? null : next }))}
                    options={[
                      { value: 'all', label: '全部' },
                      ...(facetsData?.states ?? []).map((s) => ({ value: s.value, label: s.label })),
                    ]}
                  />
                </label>
              )}
              <label className="ss-field">
                项目
                <Picker
                  label="项目"
                  value={filter.project ?? 'all'}
                  onValueChange={(next) => setFilter((f) => ({ ...f, project: next === 'all' ? null : next }))}
                  options={[
                    { value: 'all', label: '全部' },
                    ...projectOptions.map((p) => ({ value: p.value, label: `${p.label}（${p.count}）` })),
                  ]}
                />
              </label>
              {(facetsData?.tags.length ?? 0) > 0 && (
                <label className="ss-field">
                  标签
                  <Picker
                    label="标签"
                    value={filter.tags?.[0] ?? 'all'}
                    onValueChange={(next) =>
                      setFilter((f) => ({ ...f, tags: next === 'all' ? [] : [next] }))
                    }
                    options={[
                      { value: 'all', label: '全部' },
                      ...(facetsData?.tags ?? []).map((t) => ({ value: t.value, label: `${t.label}（${t.count}）` })),
                    ]}
                  />
                </label>
              )}
              <label className="ss-search">
                <Search size={16} aria-hidden />
                <Input
                  ref={searchRef}
                  className="ss-search-input"
                  value={searchDraft}
                  onChange={(e) => setSearchDraft(e.target.value)}
                  placeholder={bodyMode ? '正文关键词（≥3 字更快）' : '搜索标题 / 项目 / 平台'}
                  aria-label="搜索会话"
                />
              </label>
              <div className="ss-segment" role="group" aria-label="快捷筛选">
              <FilterChip
                active={bodyMode}
                label="正文"
                title="按会话正文全文搜索（FTS，中文按子串匹配）；关闭时搜索标题与项目"
                onClick={() => {
                  setBodyMode((v) => !v);
                  setSearchDraft('');
                }}
              />
              {!archived && (
                <>
                  <FilterChip
                    active={filter.unnamed}
                    label={`未命名${facetsData?.unnamed ? `（${facetsData.unnamed}）` : ''}`}
                    title="只看标题是「（未命名会话）」占位文案的会话"
                    onClick={() => setFilter((f) => ({ ...f, unnamed: !f.unnamed }))}
                  />
                  <FilterChip
                    active={filter.pinned}
                    label={`置顶${facetsData?.pinned ? `（${facetsData.pinned}）` : ''}`}
                    title="只看置顶的会话；置顶的会话也永远排在列表最前"
                    onClick={() => setFilter((f) => ({ ...f, pinned: !f.pinned }))}
                  />
                  <FilterChip
                    active={filter.hidden}
                    label={`已隐藏${facetsData?.hidden ? `（${facetsData.hidden}）` : ''}`}
                    title="本地隐藏的会话（含 Trae 家族远端删不掉的删除墓碑），可从这里取消隐藏"
                    onClick={() => setFilter((f) => ({ ...f, hidden: !f.hidden }))}
                  />
                </>
              )}
              </div>
              <span className="flex-1" />
              {!archived && (
                <Button size="sm" variant="soft" onClick={scan} loading={busy === 'scan'} disabled={!!busy}>
                  <RefreshCw size={16} aria-hidden />
                  重新扫描
                </Button>
              )}
            </div>
            <div className="ss-toolbar-meta">
              <label className="ss-field">
                排序
                <Picker
                  label="排序"
                  value={filter.sort ?? 'last_at'}
                  onValueChange={(next) => setFilter((f) => ({ ...f, sort: next as Filter['sort'] }))}
                  options={[
                    { value: 'last_at', label: '最近时间' },
                    { value: 'size', label: '占用大小' },
                    { value: 'msgs', label: '消息数' },
                  ]}
                />
              </label>
              <label className="ss-field">
                分组
                <Picker
                  label="分组"
                  value={group}
                  onValueChange={(next) => setGroup(next as GroupMode)}
                  options={[
                    { value: 'none', label: '不分组' },
                    { value: 'source', label: '按平台' },
                    { value: 'project', label: '按项目' },
                    ...(archived ? [] : [{ value: 'state', label: '按状态' }]),
                  ]}
                />
              </label>
              {!archived && (
                <label className="ss-field">
                  <Hint content="超过这个天数没活动的会话，扫描时自动归档" focusable={false}>
                    自动归档
                  </Hint>
                  <Picker
                    label="自动归档"
                    value={String(retention.data ?? 0)}
                    onValueChange={(next) => {
                      const days = Number(next);
                      // 走 runCmd：写设置属于动作，失败由命令面统一提示并留痕，页面不自拼错误话术
                      void runCmd('session_retention_set', { days }).then((saved) => {
                        if (saved === undefined) return;
                        qc.setQueryData(['retention'], saved);
                        toast(saved === 0 ? '已关闭自动归档' : `超过 ${saved} 天没动的会话会自动归档`);
                        refresh();
                      });
                    }}
                    options={RETENTION_CHOICES.map((choice) => ({
                      value: String(choice.days),
                      label: choice.label,
                    }))}
                  />
                </label>
              )}
            </div>
          </div>

          {/* 已隐藏视图：取消隐藏 = 恢复显示 */}
          {filter.hidden && (
            <div className="ss-note">
              <CircleAlert size={16} aria-hidden />
              <span>本地隐藏的会话（Trae 家族的「删除」也是隐藏墓碑）；取消隐藏即恢复显示。</span>
            </div>
          )}

          {/* 未命名治理：只在未命名快筛激活时出现 */}
          {!archived && filter.unnamed && (
            <div className="ss-hint-row">
              <Tooltip content="取每条会话的第一句提问当标题建议，人工确认后写入本地命名">
                <Button
                  size="sm"
                  variant="soft"
                  loading={busy === 'suggest'}
                  disabled={!!busy}
                  onClick={openSuggestTitles}
                >
                  生成标题建议
                </Button>
              </Tooltip>
              <span className="ss-subtle">建议只写本工具的显示名，客户端不受影响。</span>
            </div>
          )}

          {/* 选择操作：有选中才展开动作，没选中只留全选与一行操作提示 */}
          {hasSel ? (
            <div className="ss-selection">
              <span className="ss-selection-count">已选 {checked.size} 条</span>
              <Tooltip content="按当前筛选选中全部会话（不只是当前页）">
                <Button size="sm" variant="ghost" onClick={() => void selectAllMatching()} disabled={total === 0 || !!busy}>
                  全选{total > 0 ? `（${total}）` : ''}
                </Button>
              </Tooltip>
              <Button
                size="sm"
                variant="ghost"
                onClick={() => {
                  setChecked(new Set());
                  setSelected(null);
                }}
              >
                取消选择
              </Button>
              <span className="flex-1" />
              {archived ? (
                <>
                  <Tooltip content="取消归档后回到活跃列表">
                    <Button size="sm" disabled={!hasSel || !!busy} loading={busy === 'unarchive'} onClick={() => archiveSelected(false)}>
                      取消归档
                    </Button>
                  </Tooltip>
                  <Tooltip content="从客户端真正删除，不可恢复">
                    <Button size="sm" variant="danger" disabled={!hasSel || !!busy} loading={busy === 'purge'} onClick={purgeSelected}>
                      彻底删除
                    </Button>
                  </Tooltip>
                </>
              ) : (
                <>
                  {filter.hidden ? (
                    <Tooltip content="取消隐藏后回到活跃列表">
                      <Button size="sm" disabled={!hasSel || !!busy} loading={busy === 'hide'} onClick={() => hideSelected(false)}>
                        取消隐藏
                      </Button>
                    </Tooltip>
                  ) : (
                    <>
                      <Tooltip content="归档后不再出现在活跃列表；可见会话必须先归档才能彻底删除">
                        <Button
                          size="sm"
                          disabled={!hasSel || visibleChecked.length === 0 || !!busy}
                          loading={busy === 'archive'}
                          onClick={() => archiveSelected(true)}
                        >
                          归档{visibleChecked.length > 0 ? `（${visibleChecked.length}）` : ''}
                        </Button>
                      </Tooltip>
                      <Tooltip content="置顶：排在列表最前，不随排序变化">
                        <Button size="sm" disabled={!hasSel || !!busy} loading={busy === 'pin'} onClick={() => pinSelected(true)}>
                          置顶
                        </Button>
                      </Tooltip>
                      <Tooltip content="本地隐藏：列表不再出现，可从「已隐藏」chip 找回">
                        <Button size="sm" disabled={!hasSel || !!busy} loading={busy === 'hide'} onClick={() => hideSelected(true)}>
                          隐藏
                        </Button>
                      </Tooltip>
                    </>
                  )}
                  <Tooltip content="导出选中会话的正文为 Markdown（输出到数据目录 exports/）">
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={!hasSel || !!busy}
                      loading={busy === 'export'}
                      onClick={() => exportSelected('markdown')}
                    >
                      导出
                    </Button>
                  </Tooltip>
                  {specialChecked.length > 0 && (
                    <Tooltip content="特殊状态（已删除 / 云端 / 旧账号 / 孤立）可直接彻底删除">
                      <Button size="sm" variant="danger" disabled={!hasSel || !!busy} loading={busy === 'purge'} onClick={purgeSelected}>
                        彻底删除（{specialChecked.length}）
                      </Button>
                    </Tooltip>
                  )}
                </>
              )}
            </div>
          ) : (
            <div className="ss-hint-row">
              <Tooltip content="按当前筛选选中全部会话（不只是当前页）">
                <Button size="sm" variant="ghost" onClick={() => void selectAllMatching()} disabled={total === 0 || !!busy}>
                  全选{total > 0 ? `（${total}）` : ''}
                </Button>
              </Tooltip>
              <span className="ss-subtle">点击行查看正文 · Ctrl / Cmd + 点击多选 · 右键更多操作</span>
            </div>
          )}

          {/* 删除门槛：一行说清不可逆边界，不再堆一整段灰字 */}
          {!filter.hidden && (
            <div className="ss-note">
              <CircleAlert size={16} aria-hidden />
              <span>
                {archived ? '已归档会话可直接彻底删除；取消归档可回到活跃列表。' : '「可见」会话需先归档才能彻底删除；'}
                彻底删除会直接删客户端数据，<strong>不进回收站、无法恢复</strong>；只想移出列表请用「隐藏」。
              </span>
            </div>
          )}

          <div className="ss-table-card ss-card min-h-[140px] flex-1 overflow-auto">
            {listQuery.isLoading ? (
              // 骨架行必须待在 <tbody> 里：直接塞进 div 会被浏览器搬出表格
              <table className="ss-table w-full table-fixed border-collapse">
                <tbody>
                  <SkeletonRows rows={8} cols={(archived ? ARCHIVED_COLUMNS : SESSION_COLUMNS).length + 1} />
                </tbody>
              </table>
            ) : items.length === 0 ? (
              <div className="ss-empty">
                <EmptyState
                  archived={archived}
                  hasFilters={hasActiveFilters}
                  total={total}
                  onClear={() =>
                    setFilter((f) => ({
                      ...f,
                      source: null,
                      project: null,
                      q: null,
                      body: null,
                      unnamed: false,
                      pinned: false,
                      hidden: false,
                      tags: [],
                    }))
                  }
                  onScan={scan}
                  scanning={busy === 'scan'}
                />
              </div>
            ) : group === 'none' ? (
              <DataTable<SessionRow>
                className="ss-table w-full table-fixed border-collapse"
                stickyHead
                columns={columns}
                rows={items}
                rowKey={rowKey}
                empty={null}
                lead={{
                  width: 32,
                  head: (
                    <input
                      ref={headRef}
                      type="checkbox"
                      aria-label="选中本页全部"
                      className="accent-[var(--color-accent)]"
                      checked={allOnPage}
                      onChange={togglePage}
                    />
                  ),
                  cell: (row) => (
                    <span onClick={(e) => e.stopPropagation()}>
                      <Checkbox
                        checked={checked.has(rowKey(row))}
                        onChange={() => toggle(checked, setChecked, rowKey(row))}
                      />
                    </span>
                  ),
                }}
                onRowClick={rowClick}
                selectedKey={selected}
                onRowContextMenu={(row, event) => {
                  event.preventDefault();
                  // 右键未选中的行：把选中集换成这一行，动作语义直观
                  if (!checked.has(rowKey(row))) {
                    setChecked(new Set([rowKey(row)]));
                  }
                  setMenu({ x: event.clientX, y: event.clientY, row });
                }}
                rowClassName={(row) =>
                  `ss-row cursor-pointer ${selected === rowKey(row) ? 'ss-selected' : ''}`
                }
              />
            ) : (
              groups.map((g) => (
                <div key={g.key} className="ss-group">
                  <button
                    type="button"
                    className="ss-group-head transition-colors duration-[var(--dur-1)] hover:bg-hover"
                    onClick={() => toggle(collapsed, setCollapsed, g.key)}
                    aria-expanded={!collapsed.has(g.key)}
                  >
                    {collapsed.has(g.key) ? (
                      <ChevronRight size={12} aria-hidden className="shrink-0 text-muted" />
                    ) : (
                      <ChevronDown size={12} aria-hidden className="shrink-0 text-muted" />
                    )}
                    <span>{g.label}</span>
                    <span className="ss-group-count">{g.rows.length} 条</span>
                  </button>
                  {!collapsed.has(g.key) && (
                    <DataTable<SessionRow>
                      // 与不分组时同一套列宽：分组表格各自成表，auto 布局会让
                      // 标题特别长的那一组把整表撑宽、右侧列被挤出容器
                      className="ss-table w-full table-fixed border-collapse"
                      dense
                      columns={columns}
                      rows={g.rows}
                      rowKey={rowKey}
                      empty={null}
                      lead={{
                        width: 32,
                        cell: (row) => (
                          <span onClick={(e) => e.stopPropagation()}>
                            <Checkbox
                              checked={checked.has(rowKey(row))}
                              onChange={() => toggle(checked, setChecked, rowKey(row))}
                            />
                          </span>
                        ),
                      }}
                      onRowClick={rowClick}
                      selectedKey={selected}
                      onRowContextMenu={(row, event) => {
                        event.preventDefault();
                        if (!checked.has(rowKey(row))) {
                          setChecked(new Set([rowKey(row)]));
                        }
                        setMenu({ x: event.clientX, y: event.clientY, row });
                      }}
                      rowClassName={(row) =>
                        `ss-row cursor-pointer ${selected === rowKey(row) ? 'ss-selected' : ''}`
                      }
                    />
                  )}
                </div>
              ))
            )}
            <div ref={sentinel} className="h-px" />
            <LoadMore
              count={items.length}
              hasMore={hasNextPage}
              loading={isFetchingNextPage}
              onMore={() => void fetchNextPage()}
            />
          </div>
        </section>

        {/* ---------------------------------------------------------- 详情分栏 */}
        {/* 宽屏挂在列表右侧（42%），窄屏回落到列表下方——同一块 DOM，断点切换 */}
        {selected && (
          <aside className="ss-preview ss-card max-h-[40%] w-full flex-none overflow-auto lg:max-h-none lg:w-[42%] lg:max-w-[560px]">
            {preview.isLoading && (
              <div className="space-y-2 py-3">
                {[0, 1, 2].map((i) => (
                  <div key={i} className="h-4 skeleton-block rounded bg-hover" />
                ))}
              </div>
            )}
            {preview.data && (
              <>
                <div className="ss-preview-head">
                  <h3 className="ss-preview-title truncate">
                    {items.find((r) => rowKey(r) === selected)?.title || '（无标题）'}
                  </h3>
                  <CopyAllButton messages={preview.data.messages} />
                  <Tooltip content="关闭预览">
                    <Button
                      size="sm"
                      variant="ghost"
                      aria-label="关闭预览"
                      onClick={() => setSelected(null)}
                    >
                      ×
                    </Button>
                  </Tooltip>
                </div>
                {preview.data.truncated && (
                  <Notice className="mb-2">
                    正文太长，只显示头尾部分（共 {preview.data.total} 条，略去 {preview.data.dropped} 条）。
                  </Notice>
                )}
                {preview.data.note && (
                  <Notice tone="warn" className="mb-2">
                    {preview.data.note}
                  </Notice>
                )}
                <div className="border-t border-line pt-3">
                  <PreviewBody
                    messages={preview.data.messages}
                    highlight={filter.q ?? filter.body ?? undefined}
                  />
                </div>
              </>
            )}
          </aside>
        )}
      </div>

      {/* 右键菜单 */}
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          items={menuItemsFor(menu.row)}
          onClose={() => setMenu(null)}
        />
      )}

      {/* 编辑弹窗 */}
      {renameTarget && (
        <RenameDialog
          keyId={rowKey(renameTarget)}
          current={renameTarget.title}
          renamed={renameTarget.renamed}
          onClose={() => setRenameTarget(null)}
          onDone={refresh}
        />
      )}
      {tagsTarget && (
        <TagsDialog
          keyId={rowKey(tagsTarget)}
          allTags={(facets.data?.tags ?? []).map((t) => t.value)}
          onClose={() => setTagsTarget(null)}
          onDone={refresh}
        />
      )}
      {suggestItems && (
        <SuggestTitlesDialog
          items={suggestItems}
          onClose={() => setSuggestItems(null)}
          onDone={() => refresh()}
        />
      )}
    </div>
  );
}

// ------------------------------------------------------------------ 小组件

/** 快筛 chip：未命名 / 置顶 / 已隐藏 / 正文。 */
function FilterChip({
  active,
  label,
  title,
  onClick,
}: {
  active: boolean;
  label: string;
  title?: string;
  onClick: () => void;
}) {
  return (
    <Tooltip content={title}>
      <button
        type="button"
        // 分段控件样式在 sessions.css：选中态白底小阴影，未选中透明灰字
        // 读屏靠 aria-pressed，视觉上还有字重差
        aria-pressed={active}
        onClick={onClick}
      >
        {label}
      </button>
    </Tooltip>
  );
}

/** 空态：区分「真的没有」与「筛没了」，给下一步动作而不是一行灰字。 */
function EmptyState({
  archived,
  hasFilters,
  total,
  onClear,
  onScan,
  scanning,
}: {
  archived: boolean;
  hasFilters: boolean;
  total: number;
  onClear: () => void;
  onScan: () => void;
  scanning: boolean;
}) {
  if (hasFilters) {
    return (
      <StateBlock
        kind="empty"
        title="没有符合条件的会话"
        detail="筛选条件叠得太窄了。清空后回到全部会话，再逐项收窄。"
        action={
          <Button size="sm" variant="soft" onClick={onClear}>
            清空筛选
          </Button>
        }
      />
    );
  }
  return (
    <StateBlock
      kind="empty"
      title={archived ? '还没有已归档的会话' : total === 0 ? '还没有会话记录' : '没有符合条件的会话'}
      detail={
        archived
          ? '归档只写本地标记，不动客户端文件。在活跃列表里选会话点「归档」，就会出现在这里。'
          : total === 0
            ? '装好客户端并登录后，会话会在扫描时自动出现。'
            : '换个平台或清空搜索词再试。'
      }
      action={
        archived ? undefined : (
          <Button size="sm" variant="soft" onClick={onScan} loading={scanning}>
            重新扫描
          </Button>
        )
      }
    />
  );
}

// ------------------------------------------------------------------ 辅助

/** 归档总数：facets.archived（全部已归档行，与设置页入口同口径）。 */
function archiveCount(facets: Facets): number {
  return facets.archived;
}

function navigateArchive() {
  window.dispatchEvent(new CustomEvent('aim:navigate', { detail: 'sessions-archive' }));
}
