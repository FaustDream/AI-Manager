import { describe, expect, it } from 'vitest';
import type { LogLine } from '@/lib/types';
import { buildTrend, labelsOf, matchesLabel, parseLabel, traceOf } from './observability';

function line(overrides: Partial<LogLine> = {}): LogLine {
  return {
    schema: 2,
    ts: '2026-12-03T10:00:00.000+08:00',
    level: 'info',
    module: 'action',
    message: '签到',
    action: 'checkin',
    trigger: 'user',
    ok: true,
    ms: null,
    subject: '凌致',
    step: null,
    evidence: null,
    outcome: 'ok',
    attempts: null,
    batch: 'batch-1',
    trace_id: null,
    labels: {},
    repeat: null,
    last_ts: null,
    seq: null,
    ...overrides,
  };
}

describe('日志标签与链路', () => {
  it('优先使用写盘时的标签，旧行按同一口径推导', () => {
    const derived = labelsOf(line());
    expect(derived.map((item) => item.text)).toContain('module=action');
    expect(derived.map((item) => item.text)).toContain('account=凌致');

    const stored = labelsOf(line({ labels: { module: 'action', outcome: 'fail' } }));
    expect(stored.map((item) => item.text)).toEqual(['module=action', 'outcome=fail']);
  });

  it('链路号优先 trace_id，旧行回退到批次号', () => {
    expect(traceOf(line())).toBe('batch-1');
    expect(traceOf(line({ trace_id: 'tr-x', batch: 'batch-1' }))).toBe('tr-x');
    expect(traceOf(line({ batch: null }))).toBeNull();
  });

  it('标签表达式按 key=value 精确匹配', () => {
    expect(parseLabel('outcome=fail')).toMatchObject({ key: 'outcome', value: 'fail' });
    expect(parseLabel('outcome')).toBeNull();
    expect(matchesLabel(line(), 'outcome=ok')).toBe(true);
    expect(matchesLabel(line(), 'outcome=fail')).toBe(false);
    expect(matchesLabel(line({ labels: { outcome: 'fail' } }), 'outcome=fail')).toBe(true);
  });
});

describe('异常趋势', () => {
  it('按时间分桶并把合并次数展开成真实发生数', () => {
    const buckets = buildTrend(
      [
        line({ ts: '2026-12-03T10:00:00.000+08:00', level: 'error', repeat: 3 }),
        line({ ts: '2026-12-03T10:05:00.000+08:00', level: 'warn', repeat: 2 }),
        line({ ts: '2026-12-03T10:09:00.000+08:00', level: 'error', repeat: 1 }),
      ],
      3,
    );
    expect(buckets).toHaveLength(3);
    expect(buckets[0].error).toBe(3);
    expect(buckets[1].warn).toBe(2);
    expect(buckets[2].error).toBe(1);
    expect(buckets.reduce((sum, bucket) => sum + bucket.total, 0)).toBe(6);
  });

  it('没有可解析的时间就不画假趋势', () => {
    expect(buildTrend([])).toEqual([]);
    expect(buildTrend([line({ ts: 'not-a-time' })])).toEqual([]);
  });
});
