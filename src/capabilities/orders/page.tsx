// 订单归集：平台侧栏 + 总览 / 订单 / 趋势 / 对比四个视图。
//
// 页面是任务台：不放页面大标题与说明，筛选条件与口径都收敛成可见文案。
// 数据全量一次拉回（订单量级几千到几万），筛选、统计、分页都在前端算；
// 抓取与登录是后端任务，进度经 SSE 回到这里。
//
// 筛选分两层：`scoped` 是除状态外的全部条件（状态 chip 的单数从这里来，
// 点之前就知道还剩多少），`filtered` 再加上状态，统计与表格只认它。

import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ShoppingBag } from 'lucide-react';
import { Button, confirmAction, cn, toast } from '@/components/ui';
import { Tabs } from '@/components/ui';
import { listen } from '@/lib/events';
import { queryCmd, runCmd } from '@/lib/cmd';
import type {
  ExportColumn,
  FetchEvent,
  LoginStatus,
  OrderState,
  PlatformInfo,
} from '@/lib/types';
import { ORDER_ROW_KEY, OrdersTable } from './orders-table';
import { OrderFilters } from './filters';
import { LoginDialog } from './login-dialog';
import { ExportDialog, type ExportOptions } from './export-dialog';
import { ComparePane, OverviewPane, TrendsPane } from './panes';
import { buildBreakdown, buildMonthlySeries, buildPlatformMatrix, type BizScope } from './overview-model';
import { bizLineOf, platformNameOf, yearsOf } from './stats';
import { money } from './charts';

type View = 'overview' | 'orders' | 'trends' | 'compare';

const VIEWS = [
  { value: 'overview', label: '总览' },
  { value: 'orders', label: '订单' },
  { value: 'trends', label: '趋势' },
  { value: 'compare', label: '对比' },
];

const EMPTY_STATE_COUNTS: Record<OrderState, number> = {
  success: 0,
  pending: 0,
  refunding: 0,
  refunded: 0,
  closed: 0,
};

// 共享 Button 自带悬停上浮与按下缩放；本页按统一 brief 收敛为纯颜色反馈。
// 在调用点用 tailwind-merge 的同组覆盖抹平，不改共享组件与其他页面。
const FLAT_BUTTON =
  'transition-colors duration-[var(--dur-1)] enabled:hover:translate-y-0 enabled:active:translate-y-0 enabled:active:scale-100';

export default function OrdersPage() {
  const qc = useQueryClient();
  const [view, setView] = useState<View>('overview');
  const [keyword, setKeyword] = useState('');
  const [year, setYear] = useState('');
  const [states, setStates] = useState<OrderState[]>([]);
  const [biz, setBiz] = useState<BizScope>('all');
  const [platformFilter, setPlatformFilter] = useState<string[]>([]);
  const [month, setMonth] = useState('');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [page, setPage] = useState(1);
  const [loginPlatform, setLoginPlatform] = useState<string | null>(null);
  const [loginStatus, setLoginStatus] = useState<Record<string, LoginStatus>>({});
  const [fetching, setFetching] = useState<Record<string, boolean>>({});
  const [exportOpen, setExportOpen] = useState(false);
  const [exportColumns, setExportColumns] = useState<ExportColumn[]>([]);
  const [exportBusy, setExportBusy] = useState(false);

  const platformsQuery = useQuery({
    queryKey: ['orders-platforms'],
    queryFn: () => queryCmd('orders_platforms'),
    staleTime: 15_000,
  });
  const ordersQuery = useQuery({
    queryKey: ['orders-all'],
    queryFn: () => queryCmd('orders_all'),
    staleTime: 15_000,
  });

  const platforms: PlatformInfo[] = platformsQuery.data ?? [];
  const orders = ordersQuery.data ?? [];

  useEffect(() => {
    const offs: (() => void)[] = [];
    let alive = true;
    const add = (pending: Promise<() => void>) => {
      void pending.then((off) => {
        if (alive) offs.push(off);
        else off();
      });
    };

    add(
      listen<FetchEvent>('orders:fetch', (event) => {
        const payload = event.payload;
        if (payload.phase === 'started') {
          setFetching((current) => ({ ...current, [payload.platform]: true }));
        }
        if (payload.phase === 'completed') {
          setFetching((current) => ({ ...current, [payload.platform]: false }));
          void qc.invalidateQueries({ queryKey: ['orders-all'] });
          void qc.invalidateQueries({ queryKey: ['orders-platforms'] });
        }
      }),
    );
    add(
      listen<LoginStatus>('orders:login', (event) => {
        setLoginStatus((current) => ({ ...current, [event.payload.platform]: event.payload }));
        if (event.payload.state === 'success') {
          setLoginPlatform(null);
          void qc.invalidateQueries({ queryKey: ['orders-platforms'] });
        }
      }),
    );
    add(
      listen<{ platform: string }>('orders:captured', () => {
        void qc.invalidateQueries({ queryKey: ['orders-all'] });
      }),
    );

    return () => {
      alive = false;
      for (const off of offs) off();
    };
  }, [qc]);

  // 筛选条件一变就清掉勾选：导出「选中项」不能夹带已被筛掉、界面上看不见的订单，
  // 分页脚的「已选 N 单」也不该虚高。翻页不在这里，翻页保留勾选。
  useEffect(() => {
    setSelected(new Set());
  }, [keyword, year, states, biz, platformFilter, month]);

  const years = useMemo(() => yearsOf(orders), [orders]);

  // 除状态外的条件：状态 chip 的单数要「点之前」就是准的，所以先算这一层
  const scoped = useMemo(() => {
    const needle = keyword.trim().toLowerCase();
    return orders.filter((order) => {
      if (platformFilter.length && !platformFilter.includes(order.platform)) return false;
      if (biz !== 'all' && bizLineOf(order) !== biz) return false;
      if (year && !(order.createdAt ?? '').startsWith(year)) return false;
      if (month && !(order.createdAt ?? '').startsWith(month)) return false;
      if (needle) {
        const haystack = `${order.title} ${order.orderId} ${order.shopName} ${order.status}`.toLowerCase();
        if (!haystack.includes(needle)) return false;
      }
      return true;
    });
  }, [orders, platformFilter, biz, year, month, keyword]);

  const filtered = useMemo(
    () => (states.length ? scoped.filter((order) => states.includes(order.orderState)) : scoped),
    [scoped, states],
  );

  const stateCounts = useMemo(() => {
    const counts = { ...EMPTY_STATE_COUNTS };
    for (const order of scoped) counts[order.orderState] += 1;
    return counts;
  }, [scoped]);

  const breakdown = useMemo(() => buildBreakdown(filtered), [filtered]);
  const monthly = useMemo(() => buildMonthlySeries(filtered, 12), [filtered]);
  const matrix = useMemo(
    () => buildPlatformMatrix(filtered, (id) => platformNameOf(platforms, id)),
    [filtered, platforms],
  );

  const loginPlatformInfo = platforms.find((platform) => platform.id === loginPlatform) ?? null;

  const startLogin = async (platformId: string) => {
    setLoginPlatform(platformId);
    // 开始新一次登录先清掉上次的状态，避免弹窗闪出旧的 success / 失败文案
    setLoginStatus((current) => ({
      ...current,
      [platformId]: {
        platform: platformId,
        state: 'starting',
        message: '',
        qrImage: null,
        source: 'qr',
        ts: Date.now(),
      },
    }));
    const status = await runCmd('orders_login_start', { platform: platformId });
    if (status) {
      setLoginStatus((current) => ({ ...current, [platformId]: status }));
      // SSE 是一次性广播、断了不补发；命令返回里已经是 success 时也要关弹窗
      if (status.state === 'success') {
        setLoginPlatform(null);
        void qc.invalidateQueries({ queryKey: ['orders-platforms'] });
      }
    }
  };

  const cancelLogin = async () => {
    if (!loginPlatform) return;
    const status = await runCmd('orders_login_cancel', { platform: loginPlatform });
    if (status) setLoginStatus((current) => ({ ...current, [loginPlatform]: status }));
  };

  const fetchPlatform = async (platformId: string) => {
    const ok = await runCmd('orders_fetch_start', {
      request: {
        platform: platformId,
        range: platformId === 'jd' ? 'all' : null,
        years: platformId === 'jd' ? 5 : null,
        incremental: true,
      },
    });
    if (ok) setFetching((current) => ({ ...current, [platformId]: true }));
  };

  const fetchAll = () => {
    const targets = platforms.filter((platform) => platform.loggedIn);
    if (!targets.length) {
      toast('先在左侧登录一个平台');
      return;
    }
    for (const platform of targets) void fetchPlatform(platform.id);
  };

  const logout = async (platform: PlatformInfo) => {
    const ok = await confirmAction({
      title: `退出${platform.name}登录？`,
      message: '会删除该平台的浏览器会话（Cookie）；已抓到的订单保留。下次抓取前需要重新登录。',
      danger: true,
      okText: '退出登录',
    });
    if (!ok) return;
    await runCmd('orders_logout', { platform: platform.id });
    void qc.invalidateQueries({ queryKey: ['orders-platforms'] });
  };

  const openExport = async () => {
    if (!exportColumns.length) {
      try {
        setExportColumns(await queryCmd('orders_export_columns'));
      } catch {
        return;
      }
    }
    setExportOpen(true);
  };

  const doExport = async (options: ExportOptions) => {
    setExportBusy(true);
    try {
      const report = await runCmd('orders_export', {
        request: {
          platforms: platformFilter,
          states,
          year: year || null,
          keyword: keyword.trim(),
          columns: options.columns,
          orderKeys: options.scope === 'selected' ? [...selected] : [],
          format: options.format,
          layout: options.layout,
        },
      });
      if (report) {
        toast(`已导出 ${report.rowCount} 单：${report.fileName}`);
        setExportOpen(false);
      }
    } finally {
      setExportBusy(false);
    }
  };

  const clearAll = async () => {
    const ok = await confirmAction({
      title: '清空全部订单？',
      message: '订单库里的全部订单会被删除，登录态保留。此操作不可撤销。',
      danger: true,
      okText: '清空订单',
    });
    if (!ok) return;
    const removed = await runCmd('orders_clear');
    if (removed !== undefined) {
      setSelected(new Set());
      toast(`已清空 ${removed} 单`);
      void qc.invalidateQueries({ queryKey: ['orders-all'] });
      void qc.invalidateQueries({ queryKey: ['orders-platforms'] });
    }
  };

  const toggleSelected = (key: string) => {
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const toggleAll = (checked: boolean) => {
    const pageRows = filtered.slice((page - 1) * 100, page * 100);
    setSelected((current) => {
      const next = new Set(current);
      for (const order of pageRows) {
        const key = ORDER_ROW_KEY(order);
        if (checked) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  };

  // 侧栏点平台是单选语义：点哪个看哪个，再点同一个回到全部（与顶部 chips 共用同一状态）。
  const pickPlatform = (platformId: string) => {
    setPlatformFilter((current) =>
      current.length === 1 && current[0] === platformId ? [] : [platformId],
    );
    setPage(1);
  };

  const resetFilters = () => {
    setKeyword('');
    setYear('');
    setBiz('all');
    setStates([]);
    setPlatformFilter([]);
    setMonth('');
    setPage(1);
  };

  return (
    // 平台管理 + 筛选条 + 10 列矩阵都需要横排才读得懂：窄窗口宁可横向滚动，
    // 也不让固定侧栏把内容压成竖条（数字折行后完全无法对账）。
    <div className="flex min-h-full min-w-[880px]">
      <aside className="sticky top-0 flex h-screen w-52 shrink-0 flex-col border-r border-line">
        <div className="flex items-center justify-between gap-2 px-3 pb-1.5 pt-3">
          <span className="text-xs font-semibold text-muted">平台</span>
          <button
            type="button"
            aria-pressed={platformFilter.length === 0}
            aria-label="查看全部平台订单"
            className={cn(
              'inline-flex h-7 cursor-pointer items-center rounded-full border px-2 text-xs transition-colors duration-[var(--dur-1)]',
              platformFilter.length === 0
                ? 'border-accent/30 bg-accent-soft font-medium text-accent-strong'
                : 'border-line text-fg2 hover:bg-hover hover:text-fg',
            )}
            onClick={() => {
              setPlatformFilter([]);
              setPage(1);
            }}
          >
            全部
          </button>
        </div>

        <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto px-2 pb-2">
          {platforms.map((platform) => {
            const active = platformFilter.includes(platform.id);
            return (
              <div
                key={platform.id}
                className={cn(
                  'flex flex-col gap-3 rounded-xl border border-line bg-bg p-4 shadow-card',
                  'transition-[border-color,box-shadow,background-color] duration-[var(--dur-1)]',
                  'hover:border-line-strong hover:shadow-card-hover',
                  active && 'bg-accent-soft/60 ring-1 ring-accent/25',
                )}
              >
                {/* 卡片主体是按钮，动作区独立在按钮外：避免 button 嵌套 button 的非法结构。 */}
                <button
                  type="button"
                  aria-pressed={active}
                  aria-label={`只看${platform.name}的订单`}
                  className="flex w-full cursor-pointer flex-col gap-1 text-left"
                  onClick={() => pickPlatform(platform.id)}
                >
                  <span className="flex min-w-0 items-start gap-1.5">
                    <ShoppingBag size={14} aria-hidden className="shrink-0 text-muted" />
                    <span className="min-w-0 truncate text-sm font-medium text-fg">
                      {platform.name}
                    </span>
                    <span
                      className={cn(
                        'ml-auto inline-flex shrink-0 items-center rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset',
                        platform.loggedIn
                          ? 'bg-accent-soft text-accent-strong ring-accent/20'
                          : 'bg-card text-fg2 ring-line',
                      )}
                    >
                      {platform.loggedIn ? '已登录' : '未登录'}
                    </span>
                  </span>
                  <span className="flex w-full items-baseline gap-1.5">
                    <span className="text-sm font-semibold tabular-nums leading-none text-fg">
                      {platform.orderCount}
                    </span>
                    <span className="text-xs text-muted">单</span>
                    {platform.nickname ? (
                      <span className="min-w-0 truncate text-[11px] text-muted" title={platform.nickname}>
                        {platform.nickname}
                      </span>
                    ) : null}
                  </span>
                </button>
                <div className="flex flex-wrap items-center gap-1">
                  <Button
                    size="sm"
                    variant="ghost"
                    loading={!!fetching[platform.id]}
                    onClick={() => void fetchPlatform(platform.id)}
                    className={cn('px-1.5 text-muted enabled:hover:text-fg', FLAT_BUTTON)}
                  >
                    抓取
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => void startLogin(platform.id)}
                    className={cn('px-1.5 text-muted enabled:hover:text-fg', FLAT_BUTTON)}
                  >
                    {platform.loggedIn ? '重登' : '登录'}
                  </Button>
                  {platform.loggedIn ? (
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => void logout(platform)}
                      className={cn('ml-auto px-1.5 text-muted enabled:hover:text-fg', FLAT_BUTTON)}
                    >
                      退出
                    </Button>
                  ) : null}
                </div>
              </div>
            );
          })}
          {!platforms.length ? (
            <p className="px-1 py-2 text-xs text-muted">
              {platformsQuery.isLoading ? '正在读取平台…' : '没有可用的平台配置。'}
            </p>
          ) : null}
        </div>

        <div className="border-t border-line p-2">
          <Button
            size="sm"
            variant="ghost"
            className={cn('w-full justify-start text-muted hover:text-bad', FLAT_BUTTON)}
            onClick={() => void clearAll()}
          >
            清空订单
          </Button>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex flex-wrap items-center gap-2 px-4 py-2.5">
          <Tabs
            value={view}
            onValueChange={(next) => setView(next as View)}
            items={VIEWS}
            label="订单视图"
            size="md"
            variant="solid"
            className="self-start"
          />
          <div className="ml-auto flex items-center gap-3">
            <span className="text-xs text-muted">
              <span className="font-medium tabular-nums text-fg">{filtered.length}</span> 单 · 成功{' '}
              <span className="font-medium tabular-nums text-fg">
                {money(breakdown.paidAmount)}
              </span>
            </span>
            <Button
              variant="primary"
              onClick={() => void openExport()}
              className={cn('account-toolbar-action', FLAT_BUTTON)}
            >
              导出
            </Button>
          </div>
        </header>

        <div className="px-4 pt-2">
          <OrderFilters
            keyword={keyword}
            onKeyword={(value) => {
              setKeyword(value);
              setPage(1);
            }}
            year={year}
            onYear={(value) => {
              setYear(value);
              setPage(1);
            }}
            years={years}
            states={states}
            onStates={(value) => {
              setStates(value);
              setPage(1);
            }}
            stateCounts={stateCounts}
            biz={biz}
            onBiz={(value) => {
              setBiz(value);
              setPage(1);
            }}
            platforms={platformFilter}
            onPlatforms={(value) => {
              setPlatformFilter(value);
              setPage(1);
            }}
            platformOptions={platforms}
            month={month}
            onMonth={(value) => {
              setMonth(value);
              setPage(1);
            }}
            onReset={resetFilters}
          />
        </div>

        {/* 与账户中心一致：不另起内部滚动区，内容跟着 Shell 主滚动走，
            Shell 的 pb-24 保证最后一排内容不被固定 dock 盖住。 */}
        <div className="min-w-0 flex-1 px-4 pt-3">
          <div key={view} className="view-enter">
            {view === 'overview' ? (
              <OverviewPane
                breakdown={breakdown}
                monthly={monthly}
                matrix={matrix}
                month={month}
                activeStates={states}
                totalOrders={orders.length}
                loading={ordersQuery.isLoading}
                onState={(state) => {
                  setPage(1);
                  setStates((current) =>
                    current.includes(state)
                      ? current.filter((item) => item !== state)
                      : [...current, state],
                  );
                }}
                onMonth={(monthKey) => {
                  setPage(1);
                  // 月份本身已经限定年份：锁月时清掉年份条件，避免两个时间条件互相打架
                  if (monthKey) setYear('');
                  setMonth((current) => (current === monthKey ? '' : monthKey));
                }}
                onFetchAll={fetchAll}
                onClearFilters={resetFilters}
              />
            ) : null}
            {view === 'orders' ? (
              <OrdersTable
                orders={filtered}
                platforms={platforms}
                selected={selected}
                onToggle={toggleSelected}
                onToggleAll={toggleAll}
                page={page}
                onPage={setPage}
                totalOrders={orders.length}
                onClearFilters={resetFilters}
              />
            ) : null}
            {view === 'trends' ? (
              <TrendsPane
                monthly={monthly}
                totalOrders={orders.length}
                onClearFilters={resetFilters}
              />
            ) : null}
            {view === 'compare' ? <ComparePane matrix={matrix} /> : null}
          </div>
          {/*
            固定 dock 高约 66px、距底 16px。Shell 的 pb-24 在 fluid 的 h-full 页面上
            会被算进内容高度而非滚动空间，最后一排仍会压在胶囊下。这里用一个真实元素
            撑出滚动高度，保证任何窗口高度下表格合计行都能滚到胶囊上方。
          */}
          <div aria-hidden className="h-24 shrink-0" />
        </div>
      </div>

      <LoginDialog
        platform={loginPlatformInfo}
        status={loginPlatform ? loginStatus[loginPlatform] : undefined}
        onStart={() => {
          if (loginPlatform) void startLogin(loginPlatform);
        }}
        onCancel={() => void cancelLogin()}
        onClose={() => {
          // 关弹窗时若还在等扫码，一并取消：否则登录窗口占着 profile，抓取会一直提示「正在登录」
          if (
            loginPlatform &&
            ['starting', 'waiting', 'scanned'].includes(
              loginStatus[loginPlatform]?.state ?? '',
            )
          ) {
            void runCmd('orders_login_cancel', { platform: loginPlatform });
          }
          setLoginPlatform(null);
        }}
      />
      <ExportDialog
        open={exportOpen}
        onClose={() => setExportOpen(false)}
        columns={exportColumns}
        filteredCount={filtered.length}
        selectedCount={selected.size}
        busy={exportBusy}
        onExport={(options) => void doExport(options)}
      />
    </div>
  );
}
