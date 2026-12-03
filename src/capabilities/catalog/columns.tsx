import { Tag } from '@/components/ui';
import type { Column } from '@/components/ui/table';
import type { CatalogMedia, CatalogReleaseRow } from '@/lib/types';
import { Poster, ReleaseStamp } from './cards';
import { audienceRating, kindLabel, regionsLabel, statusLabel, statusTone, textOrUnknown } from './helpers';

// 紧凑表格只保留扫描所需的列；题材、平台、来源等明细仍由详情抽屉承载，避免一排小字堆砌。
export function catalogColumns(): Column<CatalogMedia>[] {
  return [
    {
      key: 'title',
      header: '作品',
      wrap: true,
      cell: (row) => (
        <div className="flex min-w-0 items-center gap-2.5">
          <Poster src={row.poster} title={row.title} className="w-8 shrink-0 rounded-sm" />
          <div className="min-w-0">
            <div className="truncate font-medium text-fg">{row.title}</div>
            <div className="mt-0.5 max-w-[36ch] truncate text-xs text-muted">{textOrUnknown(row.summary)}</div>
          </div>
        </div>
      ),
    },
    {
      key: 'kind',
      header: '类型',
      cell: (row) => <Tag tone="info" variant="outline" className="rounded-full px-2.5">{kindLabel(row.kind)}</Tag>,
    },
    {
      key: 'status',
      header: '发行状态',
      cell: (row) => <Tag tone={statusTone(row.status)} dot className="rounded-full px-2.5">{statusLabel(row.status)}</Tag>,
    },
    { key: 'regions', header: '国家 / 地区', truncate: true, title: (row) => regionsLabel(row.regions), cell: (row) => regionsLabel(row.regions) },
    { key: 'rating', header: '用户 / 观众评分', cell: (row) => <span className="tabular-nums">{audienceRating(row)}</span> },
    { key: 'episodes', header: '集数', cell: episodeText },
  ];
}

/** 集数：总集数 · 已发行；只有一边就给一边，都没有不猜。 */
function episodeText(row: Pick<CatalogMedia, 'episode_count' | 'aired_episodes'>): string {
  const { episode_count: total, aired_episodes: aired } = row;
  if (total && aired) return `${total} 集 · 已发行 ${aired}`;
  if (total) return `${total} 集`;
  if (aired) return `已发行 ${aired} 集`;
  return '暂无资料';
}

export function releaseColumns(): Column<CatalogReleaseRow>[] {
  return [
    { key: 'release', header: '确认发行 · 来源当地日期', wrap: true, cell: (row) => <ReleaseStamp release={row.release} /> },
    ...catalogColumns().map((column): Column<CatalogReleaseRow> => ({
      ...column,
      sortValue: undefined,
      title: column.title ? (row) => column.title!(row.media) : undefined,
      cell: (row) => column.cell(row.media),
    })),
  ];
}
