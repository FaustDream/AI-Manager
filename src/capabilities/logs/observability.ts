// 日志可观测切面：标签、链路与异常趋势。
// 数据来自日志行已有的结构化字段；旧日志缺 labels 时按同一口径临时推导，
// 不把推导结果写回文件，也不伪造后端没有的 trace。
import type { LogLine } from '@/lib/types';

export interface LabelPair {
  key: string;
  value: string;
  /** `key=value`：后端标签查询就吃这个格式，界面点击后可直接当筛选条件。 */
  text: string;
}

export interface TrendBucket {
  start: number;
  end: number;
  warn: number;
  error: number;
  total: number;
}

function clean(value: string | null | undefined): string | null {
  const text = (value ?? '').trim();
  return text ? text : null;
}

function outcomeOf(line: LogLine): string | null {
  if (clean(line.outcome)) return clean(line.outcome);
  if (line.ok === true) return 'ok';
  if (line.ok === false) return 'fail';
  return null;
}

/** 后端写入时已补标签；旧日志没带则按相同口径推导，展示口径不随文件版本变化。 */
export function labelsOf(line: LogLine): LabelPair[] {
  const stored = Object.entries(line.labels ?? {}).filter(([key, value]) => clean(key) && clean(value));
  const pairs: [string, string | null | undefined][] = stored.length
    ? stored
    : [
        ['module', line.module],
        ['action', line.action],
        ['trigger', line.trigger],
        ['outcome', outcomeOf(line)],
        ['account', line.subject],
        ['batch', line.batch],
      ];
  return pairs
    .map(([key, value]) => [clean(key) ?? '', clean(value) ?? ''] as const)
    .filter(([key, value]) => key && value)
    .sort((a, b) => a[0].localeCompare(b[0]))
    .map(([key, value]) => ({ key, value, text: `${key}=${value}` }));
}

/** 批次行共用批次号作链路；没有链路字段的旧行只认 batch，不凭空造 trace。 */
export function traceOf(line: LogLine): string | null {
  return clean(line.trace_id) ?? clean(line.batch);
}

export function parseLabel(expression: string | null | undefined): LabelPair | null {
  const text = clean(expression);
  if (!text) return null;
  const at = text.indexOf('=');
  if (at <= 0 || at === text.length - 1) return null;
  const key = text.slice(0, at).trim();
  const value = text.slice(at + 1).trim();
  if (!key || !value) return null;
  return { key, value, text: `${key}=${value}` };
}

/** 前端实时行与后端查询用同一个标签口径，避免刚写进来的行被筛掉。 */
export function matchesLabel(line: LogLine, expression: string | null | undefined): boolean {
  const wanted = parseLabel(expression);
  if (!wanted) return true;
  return labelsOf(line).some((item) => item.key === wanted.key && item.value === wanted.value);
}

/**
 * 异常趋势：按当前结果等分成 N 个时间桶，次数按合并前的真实发生数算。
 * 借 Grafana「先看趋势再看明细」的思路，但不引图表库——12 根柱子已经够判断是不是在持续报错。
 */
export function buildTrend(
  rows: Pick<LogLine, 'ts' | 'level' | 'repeat'>[],
  buckets = 12,
): TrendBucket[] {
  if (buckets <= 0 || rows.length === 0) return [];
  const times = rows
    .map((row) => Date.parse(row.ts))
    .filter((value) => Number.isFinite(value));
  if (times.length === 0) return [];
  const min = Math.min(...times);
  const max = Math.max(...times);
  const size = Math.max(max - min, 1) / buckets;
  const out: TrendBucket[] = Array.from({ length: buckets }, (_, index) => ({
    start: min + index * size,
    end: min + (index + 1) * size,
    warn: 0,
    error: 0,
    total: 0,
  }));
  for (const row of rows) {
    const ts = Date.parse(row.ts);
    if (!Number.isFinite(ts)) continue;
    const index = Math.min(buckets - 1, Math.max(0, Math.floor((ts - min) / size)));
    const weight = Math.max(1, row.repeat ?? 1);
    const bucket = out[index];
    bucket.total += weight;
    if (row.level === 'error') bucket.error += weight;
    if (row.level === 'warn') bucket.warn += weight;
  }
  return out;
}
