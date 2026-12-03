// 会话视图的列定义与行键：唯一列表使用，避免多处各写一份慢慢漂移。
import type { Column } from '@/components/ui/table';
import { Tag } from '@/components/ui';
import { fmtSize, fmtTime } from '@/lib/format';
import type { SessionRow } from '@/lib/types';
import { STATE_LABELS } from './grouping';

export const PAGE_SIZE = 100;

/** 标题列里的「本地命名」小标。 */
export function TitleMarks({ row }: { row: SessionRow }) {
  return (
    <span className="inline-flex shrink-0 items-center gap-1 align-middle">
      {row.renamed && (
        <span className="text-muted">
          <PencilIcon />
        </span>
      )}
    </span>
  );
}

function PencilIcon() {
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden>
      <path
        d="M11.3 2.2l2.5 2.5-7.6 7.6-3.3.8.8-3.3 7.6-7.6z"
        stroke="currentColor"
        strokeWidth="1.1"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/** 一行的稳定键：列表、选择集、预览都以它为准。 */
export const rowKey = (r: SessionRow) =>
  `${r.kind}|${r.source_key}|${r.account}|${r.session_id}`;

export const STATE_TONES: Record<string, 'ok' | 'warn' | 'bad' | 'muted'> = {
  visible: 'ok', archived: 'warn', deleted: 'bad', cloud: 'muted', old_account: 'muted',
  orphan: 'warn',
};

/** 主列表的列定义：标题 / 项目 / 平台 / 时间胶囊 / 规模 / 状态胶囊。
 *  「消息」和「大小」合并成「规模」一列，避免一屏七列小灰字堆成噪音；
 *  数字仍可等宽阅读，完整信息走单元格悬停。 */
export const SESSION_COLUMNS: Column<SessionRow>[] = [
  {
    key: 'title',
    header: '标题',
    truncate: true,
    // 正文搜索命中时把摘要带进悬浮：列表不加列，想要的人悬浮看
    title: (row) => row.snippet ?? undefined,
    cell: (row) => (
      <span className="ss-cell-title">
        <TitleMarks row={row} />
        <span className="truncate">{row.title || '（无标题）'}</span>
      </span>
    ),
  },
  {
    key: 'project',
    header: '项目',
    width: 144,
    truncate: true,
    className: 'ss-cell-muted',
    title: (row) => row.cwd || undefined,
    cell: (row) => row.project || '—',
  },
  { key: 'source', header: '平台', width: 144, truncate: true, className: 'ss-cell-muted', cell: (row) => row.source_label },
  // truncate 不只是省略号：它还带着 whitespace-nowrap。少了它，窗口一窄这列会把
  // 「11-13 09:20」折成两行，整张表的行高被这一列撑起来（其他列都是单行）。
  // 宽度给 128 而不是 112：125% 缩放下 112 刚好差几像素，会先省略再换行。
  {
    key: 'time',
    header: '时间',
    width: 128,
    truncate: true,
    title: (row) => fmtTime(row.last_at),
    cell: (row) => <span className="ss-time">{fmtTime(row.last_at)}</span>,
  },
  {
    key: 'scale',
    header: '规模',
    width: 128,
    truncate: true,
    className: 'ss-cell-muted',
    title: (row) => `${row.msgs ?? 0} 条消息 · ${fmtSize(row.size)}`,
    cell: (row) => (
      <span className="ss-scale">
        <strong>{row.msgs ?? '—'}</strong> 条
        <span aria-hidden>·</span>
        <span>{fmtSize(row.size)}</span>
      </span>
    ),
  },
  {
    key: 'state',
    header: '状态',
    width: 88,
    truncate: true,
    cell: (row) => (
      <Tag className="ss-state" tone={STATE_TONES[row.state] ?? 'muted'} dot>
        {STATE_LABELS[row.state] ?? row.state}
      </Tag>
    ),
  },
];
