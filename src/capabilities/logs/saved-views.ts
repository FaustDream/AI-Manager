// 日志保存视图：把一组筛选条件、时间窗与折叠偏好存成本机视图。
// 借 Grafana 的 saved query / variable 思路，但只存展示状态，不碰后端日志语义。
export type SavedViewKey = 'all' | 'alert' | 'action' | 'stat' | 'claims';
export type SavedWindowKey = '10m' | '30m' | '1h' | 'today' | '7d' | 'all' | 'custom';

export interface SavedLogView {
  id: string;
  name: string;
  view: SavedViewKey;
  minLevel: string | null;
  module: string;
  keyword: string;
  outcome: string;
  trigger: string;
  subject: string;
  /** 链路筛选：`key=value` 标签表达式与 trace_id 都是「变量」，一起存进视图。 */
  label: string;
  trace: string;
  windowKey: SavedWindowKey;
  fromDay: string | null;
  toDay: string | null;
  limit: number;
  showOk: boolean;
}

export const SAVED_VIEWS_KEY = 'aim.logs.views.v1';

const VIEWS: SavedViewKey[] = ['all', 'alert', 'action', 'stat', 'claims'];
const WINDOWS: SavedWindowKey[] = ['10m', '30m', '1h', 'today', '7d', 'all', 'custom'];
const LEVELS = new Set(['debug', 'info', 'warn', 'error']);

function text(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

function day(value: unknown): string | null {
  return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value) ? value : null;
}

/** 从 localStorage 的原始字符串读出视图；坏数据逐条丢弃，不让一条脏记录毁掉整组。 */
export function readSavedViews(raw: string | null): SavedLogView[] {
  if (!raw) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  return parsed.flatMap((item) => {
    if (!item || typeof item !== 'object') return [];
    const value = item as Record<string, unknown>;
    const id = text(value.id).trim();
    const name = text(value.name).trim();
    const view = text(value.view) as SavedViewKey;
    const windowKey = text(value.windowKey, '10m') as SavedWindowKey;
    if (!id || !name || !VIEWS.includes(view) || !WINDOWS.includes(windowKey)) return [];
    const minLevel = text(value.minLevel) || null;
    return [{
      id,
      name,
      view,
      minLevel: minLevel && LEVELS.has(minLevel) ? minLevel : null,
      module: text(value.module),
      keyword: text(value.keyword),
      outcome: text(value.outcome),
      trigger: text(value.trigger),
      subject: text(value.subject),
      label: text(value.label),
      trace: text(value.trace),
      windowKey,
      fromDay: day(value.fromDay),
      toDay: day(value.toDay),
      limit: typeof value.limit === 'number' && value.limit > 0 ? Math.min(2000, Math.floor(value.limit)) : 300,
      showOk: value.showOk === true,
    }];
  });
}

/** 同名视图覆盖旧定义；新视图追加到末尾。 */
export function upsertSavedView(list: SavedLogView[], view: SavedLogView): SavedLogView[] {
  const at = list.findIndex((item) => item.name === view.name);
  if (at < 0) return [...list, view];
  const next = [...list];
  next[at] = { ...view, id: list[at].id };
  return next;
}

export function removeSavedView(list: SavedLogView[], id: string): SavedLogView[] {
  return list.filter((item) => item.id !== id);
}
