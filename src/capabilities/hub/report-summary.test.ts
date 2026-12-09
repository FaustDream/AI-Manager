import { describe, expect, it } from 'vitest';
import { reportSummary } from './report-summary';
import type { Step } from '@/lib/types';

const step = (over: Partial<Step> = {}): Step => ({
  ok: true,
  target: 'qoder_cn',
  message: '已写入',
  path: '',
  conflict: false,
  ...over,
});

describe('reportSummary', () => {
  it('全绿只回一句，不逐条列出', () => {
    const text = reportSummary([step(), step({ target: 'trae_cn', message: '已是最新' })]);
    expect(text).toBe('部署成功');
    expect(text).not.toContain('\n');
  });

  it('有失败时只列失败项，并给出失败数', () => {
    const text = reportSummary([
      step(),
      step({ target: 'trae_cn' }),
      step({ ok: false, target: 'qoder_cn', message: '路径不存在' }),
    ]);
    expect(text).toBe('部署完成，1 项失败：qoder_cn：路径不存在');
  });

  it('同类失败去重，超过上限用「等 N 类」收口', () => {
    const steps = Array.from({ length: 40 }, (_, i) =>
      step({ ok: false, target: `client_${i % 5}`, message: '未安装' }),
    );
    const text = reportSummary(steps);
    expect(text).toContain('40 项失败');
    expect(text).toContain('等 5 类');
    expect(text.split('；')).toHaveLength(4); // 3 条示例 + 1 条收口
  });

  it('冲突项带上未覆盖说明', () => {
    const text = reportSummary([
      step({ ok: false, target: 'trae_cn', message: '同名冲突', conflict: true }),
    ]);
    expect(text).toBe('部署完成，1 项失败：trae_cn：同名冲突（同名条目非本工具写入，未覆盖）');
  });

  it('空报告与自定义文案', () => {
    expect(reportSummary([])).toBe('没有可写的软件');
    expect(reportSummary([], { empty: '已删除' })).toBe('已删除');
    expect(reportSummary([step()], { success: '44 个技能部署成功' })).toBe('44 个技能部署成功');
    expect(reportSummary([step({ ok: false })], { action: '写入' })).toContain('写入完成，1 项失败');
  });
});
