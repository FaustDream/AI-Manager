import { useEffect, useState } from 'react';
import { ImageOff } from 'lucide-react';
import { Card, Hint, Tag, cn } from '@/components/ui';
import type { CatalogMedia, CatalogRelease } from '@/lib/types';
import { trackSheen } from '@/lib/sheen';
import { audienceRating, kindLabel, listOrUnknown, posterThumb, regionsLabel, sourceLabel, statusLabel, statusTone } from './helpers';

export function Poster({ src, title, className }: { src: string | null; title: string; className?: string }) {
  const thumb = posterThumb(src);
  const [status, setStatus] = useState<'loading' | 'ready' | 'failed'>('loading');

  // 图床偶尔会一直不回包：超过 8 秒就按失败处理，别让卡片永远空着。
  useEffect(() => {
    setStatus('loading');
    if (!thumb) return;
    const timer = setTimeout(() => setStatus((state) => (state === 'loading' ? 'failed' : state)), 8000);
    return () => clearTimeout(timer);
  }, [thumb]);

  if (!thumb || status === 'failed') {
    return (
      <div className={cn('flex aspect-[2/3] flex-col items-center justify-center gap-2 overflow-hidden rounded-lg bg-bg p-2 text-xs text-muted', className)} aria-label={`${title}暂无海报`}>
        <ImageOff size={24} aria-hidden />
        <span>暂无海报</span>
      </div>
    );
  }

  return (
    <div className={cn('relative aspect-[2/3] overflow-hidden rounded-lg bg-bg', className)}>
      {status === 'loading' && (
        <div className="absolute inset-0 flex items-center justify-center bg-sunken/40 text-xs text-muted" aria-hidden>
          海报加载中…
        </div>
      )}
      <img
        src={thumb}
        alt={`${title}海报`}
        className={cn('h-full w-full object-cover transition-opacity duration-200', status === 'ready' ? 'opacity-100' : 'opacity-0')}
        loading="lazy"
        decoding="async"
        referrerPolicy="no-referrer"
        onLoad={() => setStatus('ready')}
        onError={() => setStatus('failed')}
      />
    </div>
  );
}

export function ReleaseStamp({ release }: { release: CatalogRelease }) {
  return (
    <div className="flex flex-col gap-1.5 break-words text-xs text-fg2">
      <div className="inline-flex items-center gap-1.5 text-muted">
        <span aria-hidden className="h-1.5 w-1.5 rounded-full bg-ok" />
        已确认发行
      </div>
      <div className="text-md font-medium tabular-nums text-fg">
        {release.date} · {release.local_time || '时间未知'}
      </div>
      <div className="truncate">
        {release.season !== null ? `第 ${release.season} 季 · ` : ''}{release.episode || release.title || '暂无集/章节资料'}
      </div>
      <div className="flex flex-wrap items-center gap-1.5 text-muted">
        <Tag tone="info" variant="outline" className="rounded-full px-2.5">
          {release.release_kind === 'chapter' ? '章节' : release.release_kind === 'episode' ? '单集' : release.release_kind || '发行'}
        </Tag>
        <span className="truncate">{release.platform || '平台未知'}</span>
        <span aria-hidden>·</span>
        <span className="truncate">{sourceLabel(release.source)}</span>
      </div>
    </div>
  );
}

/** 评分卡片只保留十分制数值；完整来源与原始量表仍放在悬停说明里，不占卡片正文。 */
function audienceScore(media: CatalogMedia): string | null {
  return audienceRating(media).match(/^(\d+(?:\.\d+)?)\s*\/\s*10/)?.[1] ?? null;
}

export function MediaCard({ media, release, onOpen }: { media: CatalogMedia; release?: CatalogRelease; onOpen: (key: string) => void }) {
  const score = audienceScore(media);
  return (
    <Card
      hover
      className="relative flex min-w-0 cursor-pointer flex-col gap-3 p-3 sheen-glow"
      role="button"
      tabIndex={0}
      aria-label={`查看 ${media.title} 元数据`}
      onPointerMove={(event) => trackSheen(event.currentTarget, event)}
      onClick={() => onOpen(media.key)}
      onKeyDown={(event) => {
        if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); onOpen(media.key); }
      }}
    >
      <Poster src={media.poster} title={media.title} />
      <div className="mt-auto min-h-[72px] min-w-0">
        <div className="line-clamp-2 text-md font-medium leading-5 text-fg">{media.title}</div>
        <div className="mt-2 flex flex-wrap gap-1.5">
          <Tag tone="info" variant="outline" className="rounded-full px-2.5">{kindLabel(media.kind)}</Tag>
          <Tag tone={statusTone(media.status)} dot className="rounded-full px-2.5">{statusLabel(media.status)}</Tag>
        </div>
        <div className="mt-2 flex items-end justify-between gap-2">
          <div className="min-w-0 text-xs">
            <div className="truncate tabular-nums text-fg2">
              {media.year ?? '年份未知'} · {regionsLabel(media.regions)}
            </div>
            <div className="mt-0.5 truncate text-muted">{listOrUnknown(media.platforms)}</div>
          </div>
          {score && (
            <Hint content={audienceRating(media)} focusable={false}>
              <div className="shrink-0 text-right">
                <div className="text-xl font-semibold tabular-nums text-fg">{score}</div>
                <div className="text-xs text-muted">/ 10</div>
              </div>
            </Hint>
          )}
        </div>
        {release && <div className="mt-3 border-t border-line pt-3"><ReleaseStamp release={release} /></div>}
      </div>
    </Card>
  );
}

export const CARD_GRID = 'grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6';
