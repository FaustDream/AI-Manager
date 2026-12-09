import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronLeft, ChevronRight, Grid2X2, List, RotateCcw, SlidersHorizontal, X } from 'lucide-react';
import { Button, Card, Field, Input, Notice, Picker, Section, SkeletonBlock, StateBlock, cn } from '@/components/ui';
import { DataTable } from '@/components/ui/table';
import { errMsg, queryCmd } from '@/lib/cmd';
import { listen } from '@/lib/events';
import type { CatalogFacetCount, CatalogMedia, CatalogOverview, CatalogQuery } from '@/lib/types';
import { CARD_GRID, MediaCard } from './cards';
import { catalogColumns, releaseColumns } from './columns';
import { CatalogDetailDrawer } from './detail';
import { CatalogFollowView } from './follow';
import { KIND_ORDER, MEDIA_STATUSES, formatDay, isISODate, kindLabel, mondayISO, regionLabel, shiftISO, todayISO, weekRange } from './helpers';
import { CatalogSources } from './sources';
import { Segmented } from './segmented';

const TABS = [
  { id: 'follow', label: '我的追剧' }, { id: 'daily', label: '每日发行' }, { id: 'weekly', label: '每周发行' },
  { id: 'overview', label: '概览' }, { id: 'ingestion', label: '采集管理' },
] as const;
type Tab = (typeof TABS)[number]['id'];
const FOLLOW_VIEWS = [
  { id: 'mine', label: '我的追剧' },
  { id: 'all', label: '全部作品' },
] as const;
type FollowView = (typeof FOLLOW_VIEWS)[number]['id'];
const GROUPINGS = [
  { id: 'none', label: '不分组' },
  { id: 'platform', label: '按平台' },
] as const;
type Grouping = (typeof GROUPINGS)[number]['id'];
// 只做展示层映射，未知平台直接显示 id——不为文案去改已入库字段或类型。
const PLATFORM_LABELS: Record<string, string> = {
  bilibili: '哔哩哔哩', iqiyi: '爱奇艺', tencent: '腾讯视频', youku: '优酷', mgtv: '芒果TV',
};
const EMPTY_FILTERS = { kind: '', region: '', genre: '', platform: '', status: '', year: '', rating: '' };
type Filters = typeof EMPTY_FILTERS;
const WEEKDAYS = ['一', '二', '三', '四', '五', '六', '日'];
type FilterMode = 'any' | 'all';

function FacetFilter({ id, label, value, items, disabled, onChange, region = false }: {
  id: string; label: string; value: string; items: CatalogFacetCount[]; disabled: boolean; onChange: (value: string) => void; region?: boolean;
}) {
  return <Picker
      id={id}
      label={label}
      value={value}
      disabled={disabled}
      size="sm"
      className="w-full max-w-none"
      onValueChange={onChange}
      options={[
        { value: '', label: `全部${label}` },
        ...items.map((item) => ({ value: item.key, label: `${region ? regionLabel(item.key) : item.label || item.key}（${item.count}）` })),
      ]}
    />;
}

/** 且/或切换：任一命中（or）还是同时包含（and）——同一筛选维度内部的组合方式。 */
function ModeToggle({ value, onChange, label }: { value: FilterMode; onChange: (next: FilterMode) => void; label: string }) {
  return <Segmented
    label={`${label}的组合方式`}
    value={value}
    onChange={onChange}
    options={[{ value: 'any', label: '任一' }, { value: 'all', label: '全部' }]}
  />;
}

/** 已选值的小芯片，可单个移除。 */
function SelectedTags({ items, onRemove, removeLabel }: { items: string[]; onRemove: (value: string) => void; removeLabel: (value: string) => string }) {
  if (!items.length) return null;
  return <div className="flex flex-wrap gap-1.5" role="list">
    {items.map((item) => <span key={item} role="listitem" className="flex items-center gap-1.5 rounded-full bg-sunken px-2 py-1 text-xs text-fg">
      {item}
      <button type="button" className="text-muted hover:text-fg" aria-label={removeLabel(item)} onClick={() => onRemove(item)}><X size={12} aria-hidden /></button>
    </span>)}
  </div>;
}

export function CatalogPage() {
  const qc = useQueryClient();
  const [tab, setTab] = useState<Tab>('follow');
  const [followView, setFollowView] = useState<FollowView>('mine');
  const [groupBy, setGroupBy] = useState<Grouping>('none');
  const [search, setSearch] = useState('');
  const [filters, setFilters] = useState<Filters>(EMPTY_FILTERS);
  const [genres, setGenres] = useState<string[]>([]);
  const [genreMode, setGenreMode] = useState<FilterMode>('any');
  const [cast, setCast] = useState<string[]>([]);
  const [castMode, setCastMode] = useState<FilterMode>('any');
  const [castDraft, setCastDraft] = useState('');
  const [yearFrom, setYearFrom] = useState('');
  const [yearTo, setYearTo] = useState('');
  const [date, setDate] = useState(todayISO);
  const [weekday, setWeekday] = useState<number | null>(null);
  const [sort, setSort] = useState('updated');
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(24);
  const [layout, setLayout] = useState<'grid' | 'table'>('grid');
  const [mediaKey, setMediaKey] = useState<string | null>(null);
  // 原「媒体库」落到「我的追剧 / 全部作品」子模式：列表查询与筛选都只在该子模式启用。
  const isAllMedia = tab === 'follow' && followView === 'all';
  const isList = isAllMedia || tab === 'daily' || tab === 'weekly';
  // 分组只在「全部作品」下提供，其余页签保持原列表浏览。
  const canGroup = isAllMedia;
  const isGrouped = canGroup && groupBy === 'platform';
  const isSchedule = tab === 'daily' || tab === 'weekly';
  const range = weekRange(date);
  const dateValid = isISODate(date);
  const query = useMemo<CatalogQuery>(() => ({
    search: search.trim() || null, kind: filters.kind || null, region: filters.region || null,
    genre: filters.genre || null, platform: filters.platform || null, status: filters.status || null,
    year: filters.year ? Number(filters.year) : null, min_rating: filters.rating ? Number(filters.rating) : null,
    regions: [],
    // 国外采集已停：查询口径固定为国内，命令签名不变。
    scope: 'domestic',
    genres,
    genre_mode: genres.length ? genreMode : null,
    cast,
    cast_mode: cast.length ? castMode : null,
    year_from: yearFrom ? Number(yearFrom) : null,
    year_to: yearTo ? Number(yearTo) : null,
    start: tab === 'daily' ? date : tab === 'weekly' ? range.start : null,
    end: tab === 'daily' ? shiftISO(date, 1) : tab === 'weekly' ? range.end : null,
    weekday: tab === 'weekly' ? weekday : null, sort, page, page_size: pageSize,
  }), [search, filters, tab, date, range.start, range.end, weekday, sort, page, pageSize,
      genres, genreMode, cast, castMode, yearFrom, yearTo]);
  // 分面计数跟着筛选走，但翻页/排序不该触发重算；日期无效时先不算，等用户改对。
  const facetQuery = useMemo<CatalogQuery>(() => ({
    search: query.search, kind: query.kind, region: query.region,
    genre: query.genre, platform: query.platform, status: query.status,
    year: query.year, min_rating: query.min_rating,
    regions: [],
    scope: 'domestic', genres: query.genres, genre_mode: query.genre_mode,
    cast: query.cast, cast_mode: query.cast_mode,
    year_from: query.year_from, year_to: query.year_to,
    start: dateValid ? query.start : null, end: dateValid ? query.end : null,
    weekday: query.weekday, sort: null, page: null, page_size: null,
  }), [query, dateValid]);
  const facetsQ = useQuery({ queryKey: ['catalog', 'facets', facetQuery], queryFn: () => queryCmd('catalog_facets', { query: facetQuery }) });
  const libraryQ = useQuery({ queryKey: ['catalog', 'library', query], queryFn: () => queryCmd('catalog_library', { query }), enabled: isAllMedia });
  const releasesQ = useQuery({ queryKey: ['catalog', 'releases', query], queryFn: () => queryCmd('catalog_releases', { query }), enabled: isSchedule && dateValid });
  const overviewQ = useQuery({ queryKey: ['catalog', 'overview'], queryFn: () => queryCmd('catalog_overview', { scope: 'domestic' }), enabled: tab === 'overview' });
  const columns = useMemo(catalogColumns, []);
  const scheduleColumns = useMemo(releaseColumns, []);
  const activeQ = isAllMedia ? libraryQ : releasesQ;

  // SSE 只负责使本地查询失效；页面不发起首次采集，也不另建轮询调度。
  // 热刷新（catalog:updated）会把「最近更新」排到最前，列表自动跟着刷新。
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<unknown>('catalog:updated', () => { void qc.invalidateQueries({ queryKey: ['catalog'] }); }).then((off) => {
      if (disposed) off(); else unlisten = off;
    });
    return () => { disposed = true; unlisten?.(); };
  }, [qc]);

  const changeFilter = (key: keyof Filters, value: string) => { setFilters((old) => ({ ...old, [key]: value })); setPage(1); };
  const changeDate = (value: string) => { setDate(tab === 'weekly' && isISODate(value) ? mondayISO(value) : value); setPage(1); };
  const addCast = () => {
    const name = castDraft.trim();
    if (!name || cast.includes(name)) return;
    setCast((old) => [...old, name]);
    setCastDraft('');
    setPage(1);
  };
  const changeTab = (next: Tab) => {
    setTab(next); setPage(1); setWeekday(null);
    if (next === 'weekly' && dateValid) setDate(mondayISO(date));
    if (next === 'daily' || next === 'weekly') setSort('time');
    // 发行页按时间排；回到作品浏览要还原，否则排序值不在浏览页的选项里。
    else if (next === 'follow' && sort === 'time') setSort('updated');
  };
  const changeFollowView = (next: FollowView) => {
    setFollowView(next); setPage(1);
    if (next === 'all' && sort === 'time') setSort('updated');
  };
  const searchChanged = (value: string) => {
    setSearch(value); setPage(1);
    // 「我的追剧」本地过滤即可；从概览/采集页搜索则落到「全部作品」的服务端查询。
    if (!isList && tab !== 'follow') {
      changeTab('follow');
      setFollowView('all');
    }
  };
  const resetFilters = () => {
    setSearch(''); setFilters(EMPTY_FILTERS); setGenres([]); setCast([]);
    setYearFrom(''); setYearTo(''); setWeekday(null); setPage(1);
  };
  const hasFilters = !!search || Object.values(filters).some(Boolean) || genres.length > 0
    || cast.length > 0 || !!yearFrom || !!yearTo || weekday !== null;
  const advancedCount = Object.values(filters).filter(Boolean).length + genres.length + cast.length
    + Number(Boolean(yearFrom)) + Number(Boolean(yearTo)) + Number(weekday !== null);

  return <div className="flex flex-col gap-4">
    <Card className="overflow-hidden p-0">
      <div className="flex flex-wrap items-center gap-3 border-b border-line px-4 py-3">
        <div className="min-w-0 flex-1 overflow-x-auto">
          <Segmented
            label="资料库视图"
            value={tab}
            onChange={changeTab}
            options={TABS.map((item) => ({ value: item.id, label: item.label }))}
          />
        </div>
        {tab === 'follow' && <Segmented
          label="追剧视图"
          value={followView}
          onChange={changeFollowView}
          options={FOLLOW_VIEWS.map((item) => ({ value: item.id, label: item.label }))}
        />}
        <div className="flex min-w-[220px] flex-1 items-center gap-2">
          <Input
            id="catalog-search"
            type="search"
            aria-label="搜索作品名称或别名"
            placeholder="搜索作品名称、原名、别名"
            value={search}
            className="w-full"
            onChange={(event) => searchChanged(event.target.value)}
          />
        </div>
        {isList && !isGrouped && <div
          role="group"
          aria-label="展示方式"
          className="inline-flex items-center gap-1 rounded-full bg-bg/60 p-1"
        >
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label="卡片视图"
            aria-pressed={layout === 'grid'}
            onClick={() => setLayout('grid')}
            className={cn('h-6 w-8 px-0', layout === 'grid' && 'bg-card text-fg shadow-[0_1px_2px_rgba(15,23,42,.08)] enabled:hover:bg-card')}
          >
            <Grid2X2 size={16} aria-hidden />
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label="紧凑表格"
            aria-pressed={layout === 'table'}
            onClick={() => setLayout('table')}
            className={cn('h-6 w-8 px-0', layout === 'table' && 'bg-card text-fg shadow-[0_1px_2px_rgba(15,23,42,.08)] enabled:hover:bg-card')}
          >
            <List size={16} aria-hidden />
          </Button>
        </div>}
        {canGroup && <Segmented
          label="分组方式"
          value={groupBy}
          onChange={setGroupBy}
          options={GROUPINGS.map((item) => ({ value: item.id, label: item.label }))}
        />}
      </div>

      {isList && <div className="px-4 py-3">
        <div className="flex flex-wrap items-center gap-3">
          <span className="text-xs font-medium text-fg2">类型</span>
          <Segmented
            label="作品类型"
            value={filters.kind}
            onChange={(next) => changeFilter('kind', next)}
            options={[
              { value: '', label: '全部类型' },
              ...KIND_ORDER.map((kind) => {
                const facet = facetsQ.data?.kinds.find((item) => item.key === kind);
                return {
                  value: kind as string,
                  label: `${kindLabel(kind)}${facet ? `（${facet.count}）` : ''}`,
                  disabled: facetsQ.isLoading,
                };
              }),
            ]}
          />
        </div>

        {/* 次级筛选收进原生 details：键盘可达，默认收起，避免首屏被十多个控件铺满。 */}
        <details className="mt-3 border-t border-line">
          <summary className="flex cursor-pointer list-none items-center gap-2 py-3 text-sm font-medium text-fg2">
            <SlidersHorizontal size={16} aria-hidden className="text-muted" />
            筛选条件
            {advancedCount > 0 && <span className="rounded-full bg-accent-soft px-2 py-0.5 text-xs text-accent-strong tabular-nums">{advancedCount} 项</span>}
            <span className="ml-auto text-xs font-normal text-muted">展开更多筛选</span>
          </summary>
          <div className="grid gap-3 border-t border-line bg-bg/40 p-4 sm:grid-cols-2 lg:grid-cols-4 2xl:grid-cols-8">
            <div className="min-w-0 sm:col-span-2 lg:col-span-3">
              <div className="flex flex-wrap items-center gap-2">
                <span className="shrink-0 text-xs font-medium text-fg2">题材</span>
                <SelectedTags items={genres} onRemove={(value) => { setGenres((old) => old.filter((item) => item !== value)); setPage(1); }} removeLabel={(value) => `移除题材 ${value}`} />
                <Picker label="添加题材" value="" size="sm" className="w-40" disabled={facetsQ.isLoading} onValueChange={(next) => {
                  if (next && !genres.includes(next)) { setGenres((old) => [...old, next]); setPage(1); }
                }} options={[
                  { value: '', label: genres.length ? '添加题材…' : '全部题材' },
                  ...(facetsQ.data?.genres ?? []).filter((item) => !genres.includes(item.key)).map((item) => ({ value: item.key, label: `${item.label || item.key}（${item.count}）` })),
                ]} />
                <ModeToggle value={genreMode} onChange={(next) => { setGenreMode(next); setPage(1); }} label="题材" />
              </div>
            </div>
            <div className="min-w-0 sm:col-span-2 lg:col-span-3">
              <div className="flex flex-wrap items-center gap-2">
                <span className="shrink-0 text-xs font-medium text-fg2">演员</span>
                <SelectedTags items={cast} onRemove={(value) => { setCast((old) => old.filter((item) => item !== value)); setPage(1); }} removeLabel={(value) => `移除演员 ${value}`} />
                <Input aria-label="按演员名筛选，回车添加" placeholder="演员名，回车添加" value={castDraft} className="w-40"
                  onChange={(event) => setCastDraft(event.target.value)}
                  onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); addCast(); } }} />
                <Button type="button" size="sm" variant="ghost" disabled={!castDraft.trim()} onClick={addCast}>添加</Button>
                <ModeToggle value={castMode} onChange={(next) => { setCastMode(next); setPage(1); }} label="演员" />
              </div>
            </div>
            <Field label="国家 / 地区" htmlFor="catalog-filter-region">
              <FacetFilter id="catalog-filter-region" label="国家 / 地区" value={filters.region} items={facetsQ.data?.regions ?? []} disabled={facetsQ.isLoading} onChange={(value) => changeFilter('region', value)} region />
            </Field>
            <Field label="平台" htmlFor="catalog-filter-platform">
              <FacetFilter id="catalog-filter-platform" label="平台" value={filters.platform} items={facetsQ.data?.platforms ?? []} disabled={facetsQ.isLoading} onChange={(value) => changeFilter('platform', value)} />
            </Field>
            <Field label="发行状态" htmlFor="catalog-filter-status">
              <Picker id="catalog-filter-status" label="发行状态" value={filters.status} size="sm" className="w-full max-w-none" onValueChange={(next) => changeFilter('status', next)} options={[
                { value: '', label: '全部发行状态' },
                ...Object.entries(MEDIA_STATUSES).map(([key, label]) => ({ value: key, label })),
              ]} />
            </Field>
            <Field label="年份从" htmlFor="catalog-filter-year-from">
              <Picker id="catalog-filter-year-from" label="年份从" value={yearFrom} disabled={facetsQ.isLoading} size="sm" className="w-full max-w-none" onValueChange={(next) => { setYearFrom(next); setPage(1); }} options={[
                { value: '', label: '不限' },
                ...(facetsQ.data?.years ?? []).map((year) => ({ value: String(year), label: `${year} 年` })),
              ]} />
            </Field>
            <Field label="年份到" htmlFor="catalog-filter-year-to">
              <Picker id="catalog-filter-year-to" label="年份到" value={yearTo} disabled={facetsQ.isLoading} size="sm" className="w-full max-w-none" onValueChange={(next) => { setYearTo(next); setPage(1); }} options={[
                { value: '', label: '不限' },
                ...(facetsQ.data?.years ?? []).map((year) => ({ value: String(year), label: `${year} 年` })),
              ]} />
            </Field>
            <Field label="评分下限" htmlFor="catalog-filter-rating">
              <Picker id="catalog-filter-rating" label="用户或观众评分下限，十分制" value={filters.rating} size="sm" className="w-full max-w-none" onValueChange={(next) => changeFilter('rating', next)} options={[
                { value: '', label: '用户/观众评分不限' },
                ...[6, 7, 8, 9].map((rating) => ({ value: String(rating), label: `用户/观众 ≥ ${rating} / 10` })),
              ]} />
            </Field>
            <Field label="排序" htmlFor="catalog-filter-sort">
              <Picker id="catalog-filter-sort" label="排序" value={sort} size="sm" className="w-full max-w-none" onValueChange={(next) => { setSort(next); setPage(1); }} options={[
                ...(isSchedule ? [{ value: 'time', label: '发行时间' }] : []),
                { value: 'updated', label: '最近更新' },
                { value: 'rating', label: '用户/观众评分' },
                { value: 'newest', label: isSchedule ? '近期发行优先' : '最新收录' },
                { value: 'title', label: '标题' },
                ...(!isSchedule ? [{ value: 'year', label: '年份' }] : []),
              ]} />
            </Field>
            {hasFilters && <div className="flex items-end"><Button type="button" size="sm" variant="ghost" className="h-8 text-sm" onClick={resetFilters}><RotateCcw size={16} aria-hidden />清空筛选</Button></div>}
          </div>
          {isSchedule && <div className="flex flex-wrap items-center gap-2 border-t border-line px-4 py-3">
            <span className="shrink-0 text-xs font-medium text-fg2">发行日期</span>
            <Button type="button" size="sm" variant="ghost" aria-label={tab === 'weekly' ? '上一周' : '上一天'} disabled={!dateValid} onClick={() => changeDate(shiftISO(date, tab === 'weekly' ? -7 : -1))}><ChevronLeft size={16} aria-hidden /></Button>
            <Input type="date" aria-label={tab === 'weekly' ? '选择周一至周日的任一天' : '每日发行日期'} value={date} invalid={!dateValid} onChange={(event) => changeDate(event.target.value)} />
            <Button type="button" size="sm" variant="ghost" aria-label={tab === 'weekly' ? '下一周' : '下一天'} disabled={!dateValid} onClick={() => changeDate(shiftISO(date, tab === 'weekly' ? 7 : 1))}><ChevronRight size={16} aria-hidden /></Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => changeDate(todayISO())}>{tab === 'weekly' ? '本周' : '今天'}</Button>
            {dateValid && <span className="text-xs tabular-nums text-fg2">{tab === 'weekly' ? `${formatDay(range.start)} — ${formatDay(range.last)}` : formatDay(date)}</span>}
            {tab === 'weekly' && <div className="flex flex-wrap items-center gap-2">
              <span className="shrink-0 text-xs font-medium text-fg2">发行星期</span>
              <Segmented
                label="发行星期筛选"
                value={weekday === null ? 'all' : String(weekday)}
                onChange={(next) => { setWeekday(next === 'all' ? null : Number(next)); setPage(1); }}
                options={[
                  { value: 'all', label: '全周' },
                  ...WEEKDAYS.map((label, index) => ({ value: String(index + 1), label: `周${label}` })),
                ]}
              />
            </div>}
          </div>}
        </details>
      </div>}
    </Card>
    {isList && facetsQ.isError && <Notice tone="warn">筛选项读取失败：{errMsg(facetsQ.error)} <Button type="button" size="sm" variant="ghost" onClick={() => void facetsQ.refetch()}>重试筛选项</Button></Notice>}
    {isList && (isSchedule && !dateValid ? <Notice tone="warn">请选择有效日期后查询发行日历。</Notice> : activeQ.isError ? <StateBlock kind="error" title="资料读取失败" detail={errMsg(activeQ.error)} onRetry={() => void activeQ.refetch()} /> : activeQ.isLoading ? <SkeletonBlock rows={8} /> : (
      <>
        {!activeQ.data?.items.length ? <StateBlock kind="empty" title={isSchedule ? '未采集到已确认更新，不代表当天无作品' : '没有符合条件的作品'} detail={isSchedule ? '日历仅显示来源已确认的发行记录；覆盖范围见采集管理。可切换日期、清空筛选或检查采集结果。' : '全部作品仅包含已采集元数据；可清空筛选或在采集管理检查来源覆盖。'} action={<Button type="button" size="sm" variant="soft" onClick={hasFilters ? resetFilters : () => changeTab('ingestion')}>{hasFilters ? '清空筛选' : '查看采集来源'}</Button>} /> : isAllMedia ? isGrouped ? <PlatformGroups items={libraryQ.data?.items ?? []} onOpen={setMediaKey} onlyPlatform={filters.platform} /> : layout === 'grid' ? (
          <div className={CARD_GRID}>{libraryQ.data?.items.map((media) => <MediaCard key={media.key} media={media} onOpen={setMediaKey} />)}</div>
        ) : <div className="overflow-x-auto rounded-lg border border-line bg-card"><DataTable columns={columns} rows={libraryQ.data?.items ?? []} rowKey={(row) => row.key} onRowClick={(row) => setMediaKey(row.key)} dense /></div> : layout === 'grid' ? (
          <div className={CARD_GRID}>{releasesQ.data?.items.map((row) => <MediaCard key={row.release.key} media={row.media} release={row.release} onOpen={setMediaKey} />)}</div>
        ) : <div className="overflow-x-auto rounded-lg border border-line bg-card"><DataTable columns={scheduleColumns} rows={releasesQ.data?.items ?? []} rowKey={(row) => row.release.key} onRowClick={(row) => setMediaKey(row.media.key)} dense /></div>}
        {activeQ.data && <Pagination total={activeQ.data.total} page={activeQ.data.page} pageSize={activeQ.data.page_size} loading={activeQ.isFetching} onPage={setPage} onPageSize={(size) => { setPageSize(size); setPage(1); }} />}
      </>
    ))}
    {tab === 'follow' && followView === 'mine' && <CatalogFollowView onOpen={setMediaKey} search={search} onBrowseAll={() => changeFollowView('all')} onClearSearch={() => searchChanged('')} />}
    {tab === 'overview' && (overviewQ.isError ? <StateBlock kind="error" title="概览读取失败" detail={errMsg(overviewQ.error)} onRetry={() => void overviewQ.refetch()} /> : overviewQ.isLoading ? <SkeletonBlock rows={8} /> : overviewQ.data && <Overview data={overviewQ.data} onOpen={setMediaKey} />)}
    {tab === 'ingestion' && <CatalogSources />}
    <CatalogDetailDrawer mediaKey={mediaKey} onClose={() => setMediaKey(null)} />
  </div>;
}

function PlatformGroups({ items, onOpen, onlyPlatform }: {
  items: CatalogMedia[]; onOpen: (key: string) => void; onlyPlatform: string;
}) {
  const groups = useMemo(() => {
    const map = new Map<string, CatalogMedia[]>();
    for (const media of items) {
      // 平台筛选生效时只归入被选中的那一组：否则筛了平台仍会冒出该作品的其他平台分组。
      const keys = onlyPlatform
        ? (media.platforms.includes(onlyPlatform) ? [onlyPlatform] : [])
        : media.platforms;
      for (const key of keys) {
        const bucket = map.get(key);
        if (bucket) bucket.push(media);
        else map.set(key, [media]);
      }
    }
    return Array.from(map.entries()).sort((a, b) => a[0].localeCompare(b[0]));
  }, [items, onlyPlatform]);

  if (!groups.length) return <StateBlock kind="empty" title="没有可分组的平台" detail="当前结果没有已入库的平台字段；可清空平台筛选或切回不分组。" />;
  return <div className="flex flex-col gap-4">
    <p className="px-1 text-xs text-muted">多平台作品会同时出现在对应平台分组中；分组只作用于当前页的筛选结果。</p>
    {groups.map(([platform, medias]) => <Section key={platform} title={`${PLATFORM_LABELS[platform] ?? platform} · ${medias.length} 部`} bodyClassName="p-4">
      <div className={CARD_GRID}>{medias.map((media) => <MediaCard key={media.key} media={media} onOpen={onOpen} />)}</div>
    </Section>)}
  </div>;
}

function Pagination({ total, page, pageSize, loading, onPage, onPageSize }: {
  total: number; page: number; pageSize: number; loading: boolean; onPage: (page: number) => void; onPageSize: (size: number) => void;
}) {
  const pages = Math.max(1, Math.ceil(total / pageSize));
  return <Card className="flex flex-wrap items-center justify-end gap-3 p-3 text-xs text-fg2">
    <span className="mr-auto tabular-nums" role="status">共 {total} 条 · 第 {page} / {pages} 页</span>
    <Picker label="每页条数" value={String(pageSize)} onValueChange={(next) => onPageSize(Number(next))} options={[24, 48, 100].map((size) => ({ value: String(size), label: `${size} 条 / 页` }))} />
    <Button type="button" size="sm" variant="ghost" className="text-sm" disabled={loading || page <= 1} aria-label="上一页" onClick={() => onPage(page - 1)}><ChevronLeft size={16} aria-hidden />上一页</Button>
    <Button type="button" size="sm" variant="ghost" className="text-sm" disabled={loading || page >= pages} aria-label="下一页" onClick={() => onPage(page + 1)}>下一页<ChevronRight size={16} aria-hidden /></Button>
  </Card>;
}

function Overview({ data, onOpen }: { data: CatalogOverview; onOpen: (key: string) => void }) {
  const tiles = [ ['已收录', data.total], ['今日新增', data.today_added], ['今日确认发行', data.today_releases], ['本周新增', data.week_added], ['本周更新', data.week_updated] ] as const;
  const groups: Array<[string, CatalogMedia[]]> = [['最近作品', data.latest], ['即将发行', data.upcoming], ['高分作品', data.highly_rated]];
  return <div className="flex flex-col gap-4">
    <div className="grid grid-cols-2 gap-4 sm:grid-cols-3 xl:grid-cols-5">{tiles.map(([label, value]) => <Card key={label} className="p-4"><div className="text-xs text-muted">{label}</div><div className="mt-1 text-xl font-semibold tabular-nums">{value}</div></Card>)}</div>
    {groups.map(([label, media]) => <Section key={label} title={label} bodyClassName="p-4">{media.length ? <div className={CARD_GRID}>{media.map((item) => <MediaCard key={item.key} media={item} onOpen={onOpen} />)}</div> : <StateBlock kind="empty" title="暂无符合条件的已采集资料" />}</Section>)}
  </div>;
}

export default CatalogPage;
