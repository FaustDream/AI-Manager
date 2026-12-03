// 会话列表固定按平台分组：所有平台、所有账号的会话合在一起，
// 分组只影响「怎么摆」，不影响「有哪些」——筛选是工具条的事。
import type { SessionRow } from '@/lib/types';

export const STATE_LABELS: Record<string, string> = {
  visible: '可见',
  deleted: '已删除',
  old_account: '旧账号',
  cloud: '云端',
  archived: '已归档',
  orphan: '孤立',
};

export interface RowGroup {
  key: string;
  label: string;
  rows: SessionRow[];
}

export function groupRows(rows: SessionRow[]): RowGroup[] {
  const out: RowGroup[] = [];
  const index = new Map<string, number>();
  for (const row of rows) {
    const label = row.source_label || '未知平台';
    let at = index.get(label);
    if (at === undefined) {
      at = out.length;
      index.set(label, at);
      out.push({ key: `source:${label}`, label, rows: [] });
    }
    out[at].rows.push(row);
  }
  return out;
}
