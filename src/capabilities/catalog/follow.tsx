import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { BellRing, Bookmark, CalendarDays, Search } from 'lucide-react';
import { Button, Card, Input, Picker, SkeletonBlock, StateBlock, Tag, cn } from '@/components/ui';
import { errMsg, queryCmd, runCmd } from '@/lib/cmd';
import { listen } from '@/lib/events';
import { notify } from '@/lib/notify';
import type { CatalogFollowRow } from '@/lib/types';
import { Poster } from './cards';
import { EmptyState } from './empty-state';
import { followCalendar, followLabel, formatDay, kindLabel, platformSearchUrl, progressText } from './helpers';

const FOLLOW_STATES = [
  { id: 'watching', label: '在追' },
  { id: 'want', label: '想看' },
  { id: 'shelve', label: '搁置' },
  { id: 'done', label: '看完' },
] as const;

const SEEN_KEY = 'aim.ui.follow.seen';
type SeenMap = Record<string, string>;

function readSeen(): SeenMap {
  try {
    const raw = localStorage.getItem(SEEN_KEY);
    return raw ? (JSON.parse(raw) as SeenMap) : {};
  } catch {
    return {};
  }
}
function writeSeen(map: SeenMap) {
  try {
    localStorage.setItem(SEEN_KEY, JSON.stringify(map));
  } catch { /* 私密模式等场景写不进就算了 */ }
}

/** 更新提醒：catalog:updated 刷新数据后，与上次见到的「最近发行日期」比对，
 *  更大就发桌面通知 + 标「新」。首次见到的条目只记录不提醒，避免刚收藏就轰炸。 */
function useReleaseNotifications(rows: CatalogFollowRow[] | undefined) {
  const seenRef = useRef<SeenMap | null>(null);
  useEffect(() => {
    if (!rows) return;
    const seen = seenRef.current ?? readSeen();
    const next: SeenMap = { ...seen };
    const announcements: Array<[string, string]> = [];
    for (const row of rows) {
      const latest = row.latest_release;
      if (!latest) continue;
      const previous = seen[latest_release_key(row)];
      if (previous === undefined) {
        next[latest_release_key(row)] = latest;
      } else if (latest > previous) {
        next[latest_release_key(row)] = latest;
        const episode = row.latest_episode ? ` · 第 ${row.latest_episode} 集` : '';
        announcements.push([`《${row.media.title}》有更新`, `${latest}${episode}`]);
      }
    }
    seenRef.current = next;
    writeSeen(next);
    for (const [title, body] of announcements.slice(0, 5)) {
      notify(title, body, 'aim-follow');
    }
  }, [rows]);
}

function latest_release_key(row: CatalogFollowRow): string {
  return row.media.key;
}

export function CatalogFollowView({ onOpen, search = '', onBrowseAll, onClearSearch }: {
  onOpen: (key: string) => void;
  search?: string;
  onBrowseAll: () => void;
  onClearSearch: () => void;
}) {
  const qc = useQueryClient();
  const [states, setStates] = useState<string[]>([]);
  const [onlyMissing, setOnlyMissing] = useState(false);
  const [progressDrafts, setProgressDrafts] = useState<Record<string, string>>({});
  const rowsQ = useQuery({
    queryKey: ['catalog', 'follow', states],
    queryFn: () => queryCmd('catalog_follow_list', { states: states.length ? states : null }),
  });
  useReleaseNotifications(rowsQ.data);

  // SSE：采集更新后让追剧列表重新取数（更新提醒的 diff 在 useReleaseNotifications）
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<unknown>('catalog:updated', () => { void qc.invalidateQueries({ queryKey: ['catalog', 'follow'] }); }).then((off) => {
      if (disposed) off(); else unlisten = off;
    });
    return () => { disposed = true; unlisten?.(); };
  }, [qc]);

  const setFollowState = async (key: string, state: string) => {
    if ((await runCmd('catalog_follow_set', { key, state })) === undefined) return;
    await qc.invalidateQueries({ queryKey: ['catalog', 'follow'] });
  };
  const unfollow = async (key: string) => {
    if ((await runCmd('catalog_follow_set', { key, state: null })) === undefined) return;
    await qc.invalidateQueries({ queryKey: ['catalog', 'follow'] });
  };
  const setProgress = async (key: string, watched: number | null) => {
    if (watched !== null && (!Number.isInteger(watched) || watched < 0)) return;
    const result = await runCmd('catalog_follow_progress_set', { key, watched });
    if (result === undefined) return;
    setProgressDrafts((old) => {
      const next = { ...old };
      delete next[key];
      return next;
    });
    await qc.invalidateQueries({ queryKey: ['catalog', 'follow'] });
    await qc.invalidateQueries({ queryKey: ['catalog', 'follow-row', key] });
  };
  const commitProgress = (row: CatalogFollowRow) => {
    const raw = (progressDrafts[row.media.key] ?? String(row.watched_episodes ?? 0)).trim();
    if (!raw) { void setProgress(row.media.key, null); return; }
    const value = Number(raw);
    if (!Number.isInteger(value) || value < 0) return;
    void setProgress(row.media.key, value);
  };
  const seen = readSeen();
  const isNew = (row: CatalogFollowRow) =>
    row.latest_release !== null && seen[latest_release_key(row)] !== row.latest_release;

  // 与顶部共享搜索框对接：收藏列表在本地按标题/原名/别名过滤，不另起查询与控件。
  const keyword = search.trim().toLowerCase();
  const rows = (rowsQ.data ?? []).filter((row) =>
    (!keyword || [row.media.title, row.media.original_title ?? '', ...row.media.aliases]
      .join(' ').toLowerCase().includes(keyword))
    && (!onlyMissing || (row.missing_episodes ?? 0) > 0),
  );
  const missingCount = (rowsQ.data ?? []).filter((row) => (row.missing_episodes ?? 0) > 0).length;
  const calendar = followCalendar(rows);
  const statesFilter = (
    <div className="flex flex-wrap items-center gap-3">
      <span className="shrink-0 text-xs font-medium text-fg2">状态</span>
      <div
        role="group"
        aria-label="追剧状态筛选"
        className="inline-flex items-center gap-1 rounded-full bg-bg/60 p-1"
      >
        {[{ id: 'all', label: '全部' } as const, ...FOLLOW_STATES].map((item) => {
          const active = item.id === 'all' ? states.length === 0 : states.includes(item.id);
          return (
            <Button
              key={item.id}
              type="button"
              size="sm"
              variant="ghost"
              aria-pressed={active}
              className={cn('h-6 rounded-full px-2.5 text-sm', active && 'bg-card text-fg shadow-[0_1px_2px_rgba(15,23,42,.08)] enabled:hover:bg-card')}
              onClick={() => {
                if (item.id === 'all') setStates([]);
                else setStates((old) => (old.includes(item.id) ? old.filter((s) => s !== item.id) : [...old, item.id]));
              }}
            >
              {item.label}
            </Button>
          );
        })}
      </div>
      <Button
        type="button"
        size="sm"
        variant={onlyMissing ? 'soft' : 'ghost'}
        aria-pressed={onlyMissing}
        onClick={() => setOnlyMissing((value) => !value)}
      >
        只看待补{missingCount ? ` ${missingCount}` : ''}
      </Button>
      <span className="ml-auto rounded-full bg-bg px-2.5 py-1 text-xs tabular-nums text-fg2">
        {rows.length} 部
      </span>
    </div>
  );

  return <div className="flex flex-col gap-4">
    <Card className="p-4">
      {statesFilter}
      <div className="mt-3 flex flex-wrap items-center gap-2 border-t border-line pt-3">
        <BellRing size={16} className="text-muted" aria-hidden />
        <span className="text-xs text-muted">新发行会在这里标记；桌面通知需在设置里开启</span>
      </div>
    </Card>
    {calendar.length > 0 && <Card className="p-4">
      <div className="flex items-center gap-2">
        <CalendarDays size={16} className="text-muted" aria-hidden />
        <span className="text-xs font-medium text-fg2">未来 7 天 · 我的追剧发行</span>
        <span className="text-xs text-muted">只列已收藏作品；日期来自已确认的发行记录</span>
      </div>
      <div className="mt-3 flex flex-wrap gap-2">
        {calendar.map((day) => <div key={day.date} className="min-w-[180px] flex-1 rounded-lg border border-line bg-bg/40 p-2.5">
          <div className="text-xs font-medium tabular-nums text-fg2">{formatDay(day.date)}</div>
          <ul className="mt-1.5 space-y-1">
            {day.rows.slice(0, 4).map((row) => <li key={row.media.key}>
              <button type="button" className="max-w-full cursor-pointer truncate text-left text-xs text-fg hover:underline" onClick={() => onOpen(row.media.key)}>
                {row.media.title}{row.latest_episode ? ` · ${row.latest_episode}` : ''}
              </button>
            </li>)}
          </ul>
          {day.rows.length > 4 && <div className="mt-1 text-xs text-muted">还有 {day.rows.length - 4} 部</div>}
        </div>)}
      </div>
    </Card>}
    {rowsQ.isError ? <StateBlock kind="error" title="追剧列表读取失败" detail={errMsg(rowsQ.error)} onRetry={() => void rowsQ.refetch()} />
      : rowsQ.isLoading ? <SkeletonBlock rows={6} />
        : rows.length === 0 ? <EmptyState
          icon={keyword ? Search : Bookmark}
          title={keyword ? '没有匹配的作品' : '还没有收藏的作品'}
          description={keyword ? '换个关键词，或清空上方搜索框。' : '在「全部作品」打开任意作品的详情，用「追剧状态」加入追剧；有新发行时会出现在这里并弹提醒。'}
          action={keyword
            ? { label: '清空搜索', onClick: onClearSearch }
            : { label: '去全部作品', onClick: onBrowseAll }}
        />
          : <div className="flex flex-col gap-3">
            {rows.map((row) => (
              <Card key={row.media.key} className="p-4">
                <div className="flex items-start gap-3">
                  <button type="button" className="shrink-0 cursor-pointer" aria-label={`打开《${row.media.title}》详情`} onClick={() => onOpen(row.media.key)}>
                    <Poster src={row.media.poster} title={row.media.title} className="w-14" />
                  </button>
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <button type="button" className="break-all text-left text-md font-medium text-fg hover:underline" onClick={() => onOpen(row.media.key)}>{row.media.title}</button>
                      <Tag tone="accent" className="rounded-full px-2.5">{followLabel(row.state)}</Tag>
                      {isNew(row) && <Tag tone="ok" dot className="rounded-full px-2.5">新</Tag>}
                      <span className="text-xs text-muted">{kindLabel(row.media.kind)}</span>
                    </div>
                    <div className="mt-2 flex items-center gap-1.5 text-xs text-fg2">
                      <CalendarDays size={16} aria-hidden className="shrink-0 text-muted" />
                      <span className="truncate tabular-nums">
                        {row.latest_release ?? '暂无发行记录'}{row.latest_episode ? ` · 第 ${row.latest_episode} 集` : ''}
                        {row.next_release ? ` · 即将更新 ${row.next_release}` : ''}
                      </span>
                    </div>
                    <div className="mt-1 flex flex-wrap items-center gap-1.5">
                      {row.media.platforms.slice(0, 6).map((platform) => {
                        const url = platformSearchUrl(platform, row.media.title);
                        return url ? <Button key={platform} type="button" size="sm" variant="ghost" onClick={() => void runCmd('open_external', { url })}>
                          去 {platform === 'bilibili' ? '哔哩哔哩' : platform === 'iqiyi' ? '爱奇艺' : platform === 'tencent' ? '腾讯视频' : platform === 'youku' ? '优酷' : platform === 'mgtv' ? '芒果TV' : platform} 看
                        </Button> : null;
                      })}
                    </div>
                    <div className="mt-2 flex flex-wrap items-center gap-2 border-t border-line pt-2 text-xs">
                      <span className="text-muted">进度</span>
                      <span className="tabular-nums text-fg2">{progressText(row)}</span>
                      <Input
                        type="number"
                        min={0}
                        aria-label={`设置《${row.media.title}》已看集数`}
                        className="h-7 w-20"
                        value={progressDrafts[row.media.key] ?? String(row.watched_episodes ?? 0)}
                        onChange={(event) => setProgressDrafts((old) => ({ ...old, [row.media.key]: event.target.value }))}
                        onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commitProgress(row); } }}
                      />
                      <Button type="button" size="sm" variant="ghost" onClick={() => commitProgress(row)}>更新</Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        disabled={row.media.aired_episodes === null && row.media.chapter_count === null}
                        onClick={() => void setProgress(row.media.key, row.media.aired_episodes ?? row.media.chapter_count ?? null)}
                      >
                        标为全看
                      </Button>
                      {row.watched_episodes !== null && <Button type="button" size="sm" variant="ghost" onClick={() => void setProgress(row.media.key, null)}>清除</Button>}
                    </div>
                  </div>
                  <div className="flex shrink-0 flex-col items-end gap-1.5">
                    <Picker label="追剧状态" value={row.state} size="sm" onValueChange={(next) => void setFollowState(row.media.key, next)} options={FOLLOW_STATES.map((item) => ({ value: item.id, label: item.label }))} />
                    <Button type="button" size="sm" variant="ghost" onClick={() => void unfollow(row.media.key)}>取消收藏</Button>
                  </div>
                </div>
              </Card>
            ))}
          </div>}
  </div>;
}
