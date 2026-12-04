// 会话列表：所有平台、所有账号合在一起，固定按平台分组、最近时间排序。
// 工具条只有搜索 / 平台 / 状态三项；未命名会话不占列表行，由聚合卡片统一计数与清理。
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useEffect, useMemo, useRef, useState } from 'react';
import { ChevronDown, ChevronRight, CircleAlert, RefreshCw, Search } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Checkbox, Input, SkeletonRows, StateBlock } from '@/components/ui/form';
import { Notice, Picker } from '@/components/ui';
import './sessions.css';
import { DataTable, LoadMore, type RowActivateEvent } from '@/components/ui/table';
import { toast } from '@/components/ui/toast';
import { useProgress } from '@/lib/progress';
import { onFocusSession } from '@/lib/nav';
import type { Facets, Filter, Preview, SessionRow } from '@/lib/types';
import { groupRows } from './grouping';
import { PAGE_SIZE, SESSION_COLUMNS, rowKey } from './model';
import { CopyAllButton, PreviewBody } from './preview';
import { ContextMenu, type MenuItem } from './actions-menu';
import { RenameDialog, SessionIdsDialog, SuggestTitlesDialog, TagsDialog, fetchSuggestions } from './dialogs';

/** 未命名会话的固定筛选：跨全部平台，不走列表里的其它筛选条件。 */
const ALL_UNNAMED: Filter = {
  source: null,
  account: null,
  project: null,
  state: null,
  q: null,
  origin: null,
  unnamed: true,
  exclude_unnamed: false,
  pinned: false,
  hidden: false,
  body: null,
  tags: [],
  sort: 'last_at',
};

/** `embedded=true`：嵌在技能 MCP 页的会话标签里，页头不再重复标题与定位语。 */
export function SessionListPage({ embedded = false }: { embedded?: boolean }) {
  const qc = useQueryClient();

  const [filter, setFilter] = useState<Filter>(() => ({
    source: null,
    state: null,
    q: null,
    origin: null,
    unnamed: false,
    exclude_unnamed: true,
    account: null,
    project: null,
    pinned: false,
    hidden: false,
    body: null,
    tags: [],
    sort: 'last_at',
  }));
  // 搜索框草稿与后端筛选分离：防抖 250ms，一个词同时搜标题 / 平台 / 项目 / 正文
  const [searchDraft, setSearchDraft] = useState('');
  // 选中与分组折叠；分组固定按平台（不按账号）
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [selected, setSelected] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; row: SessionRow } | null>(null);
  const [renameTarget, setRenameTarget] = useState<SessionRow | null>(null);
  const [tagsTarget, setTagsTarget] = useState<SessionRow | null>(null);
  const [idsTarget, setIdsTarget] = useState<SessionRow | null>(null);
  const [unnamedChoice, setUnnamedChoice] = useState<'keep' | 'purge'>('keep');
  const [unnamedPurging, setUnnamedPurging] = useState(false);
  const [unnamedPurgeTotal, setUnnamedPurgeTotal] = useState(0);
  const [purgeStartedAt, setPurgeStartedAt] = useState(0);
  const purgeProgress = useProgress('session_purge');
  const [suggestItems, setSuggestItems] = useState<Awaited<ReturnType<typeof fetchSuggestions>>>(null);

  const searchRef = useRef<HTMLInputElement | null>(null);

  const facets = useQuery<Facets>({
    queryKey: ['facets'],
    queryFn: () => queryCmd('session_facets'),
  });

  const platformOptions = facets.data?.sources ?? [];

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
      setFilter((f) => ({ ...f, q: searchDraft.trim() || null, body: null }));
    }, 250);
    return () => window.clearTimeout(timer);
  }, [searchDraft]);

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
  const hasSel = checked.size > 0;

  /** 一键全选：按当前筛选选中全部（不只是已加载的这页）。 */
  const selectAllMatching = async () => {
    const keys = await runCmd('session_keys', { filter });
    if (keys === undefined) return;
    setChecked(new Set(keys));
    toast(`已选中 ${keys.length} 条`);
  };

  // ------------------------------------------------------------- 批量动作

  const purgeSelected = () =>
    runBusy('purge', async () => {
      const keys = checkedRows.map(rowKey);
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

  // 未命名治理：跨全部平台取 keys，向后端要标题建议（改的是本地显示名）
  const openSuggestTitles = () =>
    runBusy('suggest', async () => {
      const keys = await runCmd('session_keys', { filter: ALL_UNNAMED });
      if (keys === undefined || keys.length === 0) {
        toast('没有未命名会话');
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

  // 未命名聚合卡片的单选动作：选中即删，不进列表、不需要先归档
  const purgeUnnamed = () =>
    runBusy('purge', async () => {
      const keys = await runCmd('session_keys', { filter: ALL_UNNAMED });
      if (keys === undefined || keys.length === 0) {
        setUnnamedChoice('keep');
        return;
      }
      const clients = await queryCmd('session_running_clients', { keys }).catch(
        () => [] as string[],
      );
      const ok = await confirmAction({
        title: '彻底删除未命名会话',
        message:
          `彻底删除全部 ${keys.length} 条未命名会话？\n\n` +
          '会从对应客户端真正删掉数据，不可恢复。' +
          (clients.length ? `\n\n需要先临时关闭：${clients.join('、')}（删完自动重启）` : ''),
        danger: true,
      });
      if (!ok) {
        setUnnamedChoice('keep');
        return;
      }
      setUnnamedPurgeTotal(keys.length);
      setPurgeStartedAt(Date.now());
      setUnnamedPurging(true);
      try {
        await runCmd('session_purge', { keys });
        // 快删时进度条一闪而过看不清，走满后短暂停留再收掉
        await new Promise((resolve) => window.setTimeout(resolve, 600));
      } finally {
        setUnnamedPurging(false);
        setUnnamedChoice('keep');
        setChecked(new Set());
        setSelected(null);
        refresh();
      }
    });

  // ------------------------------------------------------------- 右键菜单

  const menuItemsFor = (row: SessionRow): MenuItem[] => {
    // 右键的行已在选中集里 = 动作作用于整批；否则只作用于这一行
    const inBatch = checked.has(rowKey(row));
    const targets = inBatch ? checkedRows : [row];
    const keys = targets.map(rowKey);
    return [
      {
        label: '打开预览',
        onSelect: () => setSelected(rowKey(row)),
      },
      {
        label: '重命名…',
        onSelect: () => setRenameTarget(row),
      },
      {
        label: '设置标签…',
        onSelect: () => setTagsTarget(row),
      },
      {
        label: '会话 ID…',
        onSelect: () => setIdsTarget(row),
      },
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

  const groups = useMemo(() => groupRows(items), [items]);

  // 平台已在组头上，列里不再重复一遍。
  const columns = SESSION_COLUMNS.filter((column) => column.key !== 'source');

  const total = listQuery.data?.pages[0]?.total ?? 0;
  const facetsData = facets.data;
  const unnamedCount = facetsData?.unnamed ?? 0;
  // 只认这次删除开始之后到达的进度，避免上一批的残留读数闪一下
  const livePurge = purgeProgress && purgeProgress.updatedAt >= purgeStartedAt ? purgeProgress : null;
  const unnamedPurgeDone = livePurge?.done ?? 0;
  const unnamedPurgeSize = livePurge?.total || unnamedPurgeTotal;
  const unnamedPurgePct =
    unnamedPurgeSize > 0
      ? Math.min(100, Math.round((unnamedPurgeDone / unnamedPurgeSize) * 100))
      : 0;
  const hasActiveFilters = filter.source !== null || filter.q !== null || filter.state !== null;

  return (
    <div className={`ss-page stagger flex flex-col overflow-auto ${embedded ? '' : 'h-full'}`}>
      <div className={selected ? 'flex min-h-0 flex-1 flex-col gap-4 lg:flex-row' : 'flex flex-col gap-4'}>
        {/* ---------------------------------------------------------- 列表区 */}
        <section className={selected ? 'flex min-h-0 min-w-0 flex-1 flex-col gap-4' : 'flex min-h-0 flex-col gap-4'}>
          {/* 页头：标题 / 大数指标 / 一句定位 / 一个跨页动作 */}
          <div className="ss-header">
            {!embedded && <h2 className="ss-title">会话</h2>}
            <span className="ss-stat">
              <strong className="tabular-nums">{total}</strong> 条会话
            </span>
            {!embedded && <span className="ss-subtle">跨平台会话库 · 按平台分组 · 最近时间优先</span>}
            <span className="flex-1" />
            <Button size="sm" variant="soft" onClick={scan} loading={busy === 'scan'} disabled={!!busy}>
              <RefreshCw size={16} aria-hidden />
              重新扫描
            </Button>
          </div>

          {/* 工具条：只有搜索、平台、状态三个过滤 */}
          <div className="ss-toolbar ss-card">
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
            <label className="ss-search">
              <Search size={16} aria-hidden />
              <Input
                ref={searchRef}
                className="ss-search-input"
                value={searchDraft}
                onChange={(e) => setSearchDraft(e.target.value)}
                placeholder="搜索会话（标题 / 正文 / 项目 / 平台）"
                aria-label="搜索会话"
              />
            </label>
          </div>

          {/* 删除进行中：进度条与原卡片互斥，用户能看到已经处理到第几条 */}
          {unnamedPurging && (
            <div className="ss-unnamed ss-card" role="status" aria-live="polite">
              <div className="ss-unnamed-count">正在彻底删除未命名会话…</div>
              <div
                className="ss-purge-track"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={unnamedPurgePct}
                aria-label="未命名会话删除进度"
              >
                <div className="ss-purge-fill" style={{ width: `${unnamedPurgePct}%` }} />
              </div>
              <span className="ss-subtle tabular-nums">
                {unnamedPurgeDone} / {unnamedPurgeSize} 条
                {livePurge && livePurge.fail > 0 ? ` · 失败 ${livePurge.fail}` : ''}
              </span>
            </div>
          )}

          {/* 未命名会话不占列表行：跨全部平台只报总数，由这里决定保留还是删除 */}
          {unnamedCount > 0 && !unnamedPurging && (
            <div className="ss-unnamed ss-card">
              <div className="ss-unnamed-count">
                发现 <strong className="tabular-nums">{unnamedCount}</strong> 条未命名会话（所有平台）
              </div>
              <label className="ss-unnamed-option">
                <input
                  type="radio"
                  name="unnamed-sessions"
                  checked={unnamedChoice === 'keep'}
                  onChange={() => setUnnamedChoice('keep')}
                />
                保留
              </label>
              <label className="ss-unnamed-option">
                <input
                  type="radio"
                  name="unnamed-sessions"
                  checked={unnamedChoice === 'purge'}
                  disabled={!!busy}
                  onChange={() => {
                    setUnnamedChoice('purge');
                    void purgeUnnamed();
                  }}
                />
                彻底删除这些未命名会话
              </label>
              <span className="flex-1" />
              <Button
                size="sm"
                variant="soft"
                loading={busy === 'suggest'}
                disabled={!!busy}
                onClick={openSuggestTitles}
              >
                生成标题建议
              </Button>
            </div>
          )}

          {/* 选择操作：有选中才展开动作，没选中只留全选 */}
          {hasSel ? (
            <div className="ss-selection">
              <span className="ss-selection-count">已选 {checked.size} 条</span>
              <Button size="sm" variant="ghost" onClick={() => void selectAllMatching()} disabled={total === 0 || !!busy}>
                全选{total > 0 ? `（${total}）` : ''}
              </Button>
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
              {checkedRows.length === 1 && (
                <>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={!!busy}
                    onClick={() => setRenameTarget(checkedRows[0])}
                  >
                    重命名
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={!!busy}
                    onClick={() => setIdsTarget(checkedRows[0])}
                  >
                    会话 ID
                  </Button>
                </>
              )}
              <Button
                size="sm"
                variant="ghost"
                disabled={!hasSel || !!busy}
                loading={busy === 'export'}
                onClick={() => exportSelected('markdown')}
              >
                导出
              </Button>
              <Button size="sm" variant="danger" disabled={!hasSel || !!busy} loading={busy === 'purge'} onClick={purgeSelected}>
                彻底删除（{checkedRows.length}）
              </Button>
            </div>
          ) : (
            <div className="ss-hint-row">
              <Button size="sm" variant="ghost" onClick={() => void selectAllMatching()} disabled={total === 0 || !!busy}>
                全选{total > 0 ? `（${total}）` : ''}
              </Button>
            </div>
          )}

          {/* 不可逆边界 */}
          <div className="ss-note">
            <CircleAlert size={16} aria-hidden />
            <span>
              彻底删除选中会话会直接删客户端数据，<strong>不进回收站、无法恢复</strong>。
            </span>
          </div>

          <div className="ss-table-card ss-card min-h-[140px] flex-1 overflow-auto">
            {listQuery.isLoading ? (
              // 骨架行必须待在 <tbody> 里：直接塞进 div 会被浏览器搬出表格
              <table className="ss-table w-full table-fixed border-collapse">
                <tbody>
                  <SkeletonRows rows={8} cols={SESSION_COLUMNS.length + 1} />
                </tbody>
              </table>
            ) : items.length === 0 ? (
              <div className="ss-empty">
                <EmptyState
                  hasFilters={hasActiveFilters}
                  total={total}
                  onClear={() =>
                    setFilter((f) => ({ ...f, source: null, state: null, q: null }))
                  }
                  onScan={scan}
                  scanning={busy === 'scan'}
                />
              </div>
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
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label="关闭预览"
                    onClick={() => setSelected(null)}
                  >
                    ×
                  </Button>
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
                    highlight={filter.q ?? undefined}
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
      {idsTarget && (
        <SessionIdsDialog
          keyId={rowKey(idsTarget)}
          row={idsTarget}
          onClose={() => setIdsTarget(null)}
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

/** 空态：区分「真的没有」与「筛没了」，给下一步动作而不是一行灰字。 */
function EmptyState({
  hasFilters,
  total,
  onClear,
  onScan,
  scanning,
}: {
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
      title={total === 0 ? '还没有会话记录' : '没有符合条件的会话'}
      detail={
        total === 0
          ? '装好客户端并登录后，会话会在扫描时自动出现。'
          : '换个平台或清空搜索词再试。'
      }
      action={
        <Button size="sm" variant="soft" onClick={onScan} loading={scanning}>
          重新扫描
        </Button>
      }
    />
  );
}
