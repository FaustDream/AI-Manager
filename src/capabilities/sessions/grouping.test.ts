// 分组器固定按平台聚合：同一批行的组名、组数必须稳定。
import { describe, expect, it } from 'vitest';
import type { SessionRow } from '@/lib/types';
import { groupRows } from './grouping';

const row = (over: Partial<SessionRow>): SessionRow =>
  ({
    kind: 'workbuddy',
    source_key: 'cn',
    source_label: 'WorkBuddy 国内版',
    account: 'u1',
    account_label: '凌致',
    session_id: 's1',
    title: 't',
    last_at: null,
    msgs: 1,
    size: 1,
    state: 'visible',
    has_body: true,
    project: 'AI Manager',
    cwd: 'D:/AI Manager',
    pinned: false,
    renamed: false,
    snippet: null,
    ...over,
  }) as SessionRow;

describe('groupRows', () => {
  const rows = [
    row({ session_id: 'a', source_label: 'WorkBuddy 国内版' }),
    row({ session_id: 'b', source_label: 'WorkBuddy 国内版' }),
    row({ session_id: 'c', source_label: 'Qoder CN', state: 'cloud' }),
  ];

  it('按平台聚合，顺序按首次出现', () => {
    const groups = groupRows(rows);
    expect(groups.map((g) => g.label)).toEqual(['WorkBuddy 国内版', 'Qoder CN']);
    expect(groups[0].rows).toHaveLength(2);
    expect(groups[1].rows).toHaveLength(1);
  });

  it('各平台独立成组，不按账号合并', () => {
    const groups = groupRows([
      row({ source_label: 'Qoder CN', source_key: 'qoder_cn', account: 'u1' }),
      row({ source_label: 'Qoder CN', source_key: 'qoder_cn', account: 'u2' }),
      row({ source_label: 'Qoder 国际版', source_key: 'qoder_intl' }),
    ]);
    expect(groups.map((g) => g.label)).toEqual(['Qoder CN', 'Qoder 国际版']);
    expect(groups[0].rows).toHaveLength(2);
  });

  it('缺平台名时给可读的兜底标签，组键带维度前缀', () => {
    const groups = groupRows([row({ source_label: '' })]);
    expect(groups[0].label).toBe('未知平台');
    expect(groups[0].key).toBe('source:未知平台');
  });
});
