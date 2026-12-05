// 订单归集：平台侧栏 + 总览 / 订单 / 趋势 / 对比四个视图。
//
// 页面是任务台：不放页面大标题与说明，筛选条件与口径都收敛成可见文案。
// 数据全量一次拉回（订单量级几千到几万），筛选、统计、分页都在前端算；
// 抓取与登录是后端任务，进度经 SSE 回到这里。

import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Button, Tag, confirmAction, toast } from '@/components/ui';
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

  const years = useMemo(() => yearsOf(orders), [orders]);

  const filtered = useMemo(() => {
    const needle = keyword.trim().toLowerCase();
    return orders.filter((order) => {
      if (platformFilter.length && !platformFilter.includes(order.platform)) return false;
      if (states.length && !states.includes(order.orderState)) return false;
      if (biz !== 'all' && bizLineOf(order) !== biz) return false;
      if (year && !(order.createdAt ?? '').startsWith(year)) return false;
      if (month && !(order.createdAt ?? '').startsWith(month)) return false;
      if (needle) {
        const haystack = `${order.title} ${order.orderId} ${order.shopName} ${order.status}`.toLowerCase();
        if (!haystack.includes(needle)) return false;
      }
      return true;
    });
  }, [orders, platformFilter, states, biz, year, month, keyword]);

  const breakdown = useMemo(() => buildBreakdown(filtered), [filtered]);
  const monthly = useMemo(() => buildMonthlySeries(filtered, 12), [filtered]);
  const matrix = useMemo(
    () => buildPlatformMatrix(filtered, (id) => platformNameOf(platforms, id)),
    [filtered, platforms],
  );

  const loginPlatformInfo = platforms.find((platform) => platform.id === loginPlatform) ?? null;

  const startLogin = async (platformId: string) => {
    setLoginPlatform(platformId);
    const status = await runCmd('orders_login_start', { platform: platformId });
    if (status) setLoginStatus((current) => ({ ...current, [platformId]: status }));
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

  return (
    <div className="flex h-full min-h-0">
      <aside className="flex w-52 shrink-0 flex-col gap-2 overflow-y-auto border-r border-line p-3">
        <div className="text-xs font-semibold text-muted">平台</div>
        {platforms.map((platform) => (
          <div key={platform.id} className="rounded-lg border border-line p-2.5">
            <div className="flex items-center justify-between gap-1.5">
              <span className="text-sm font-medium text-fg">{platform.name}</span>
              <Tag tone={platform.loggedIn ? 'ok' : 'muted'}>
                {platform.loggedIn ? '已登录' : '未登录'}
              </Tag>
            </div>
            <div className="mt-1 truncate text-xs text-muted" title={platform.nickname || undefined}>
              {platform.orderCount} 单{platform.nickname ? ` · ${platform.nickname}` : ''}
            </div>
            <div className="mt-2 flex flex-wrap gap-1">
              <Button size="sm" variant="ghost" onClick={() => void startLogin(platform.id)}>
                {platform.loggedIn ? '重新登录' : '登录'}
              </Button>
              <Button
                size="sm"
                variant="soft"
                loading={!!fetching[platform.id]}
                onClick={() => void fetchPlatform(platform.id)}
              >
                抓取
              </Button>
              {platform.loggedIn ? (
                <Button size="sm" variant="ghost" onClick={() => void logout(platform)}>
                  退出
                </Button>
              ) : null}
            </div>
          </div>
        ))}
        {!platforms.length ? (
          <p className="text-xs text-muted">
            {platformsQuery.isLoading ? '正在读取平台…' : '没有可用的平台配置。'}
          </p>
        ) : null}
        <div className="mt-auto flex flex-col gap-1.5 pt-2">
          <Button size="sm" variant="ghost" onClick={() => void openExport()}>
            导出订单
          </Button>
          <Button size="sm" variant="ghost" onClick={() => void clearAll()}>
            清空订单
          </Button>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex flex-wrap items-center gap-2 border-b border-line px-4 py-2.5">
          <Tabs
            value={view}
            onValueChange={(next) => setView(next as View)}
            items={VIEWS}
            label="订单视图"
          />
          <span className="ml-auto text-xs text-muted">
            {filtered.length} 单 · 成功 {money(breakdown.paidAmount)}
            {month ? ` · 已锁 ${month}` : ''}
          </span>
          {month ? (
            <Button size="sm" variant="ghost" onClick={() => setMonth('')}>
              清除月份
            </Button>
          ) : null}
          <Button size="sm" variant="soft" onClick={() => void openExport()}>
            导出
          </Button>
        </header>

        <div className="border-b border-line px-4 py-2">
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
          />
        </div>

        <div className="min-h-0 flex-1 overflow-auto p-4">
          {view === 'overview' ? (
            <OverviewPane
              breakdown={breakdown}
              monthly={monthly}
              matrix={matrix}
              onState={(state) =>
                setStates((current) =>
                  current.includes(state)
                    ? current.filter((item) => item !== state)
                    : [...current, state],
                )
              }
              onMonth={(monthKey) => setMonth((current) => (current === monthKey ? '' : monthKey))}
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
            />
          ) : null}
          {view === 'trends' ? <TrendsPane monthly={monthly} /> : null}
          {view === 'compare' ? <ComparePane matrix={matrix} /> : null}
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
