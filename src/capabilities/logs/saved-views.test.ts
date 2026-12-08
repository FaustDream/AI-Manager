import { describe, expect, it } from 'vitest';
import {
  readSavedViews,
  removeSavedView,
  upsertSavedView,
  type SavedLogView,
} from './saved-views';

function view(overrides: Partial<SavedLogView> = {}): SavedLogView {
  return {
    id: 'v1',
    name: '账号切换失败',
    view: 'action',
    minLevel: 'warn',
    module: 'action',
    keyword: '切换',
    outcome: 'fail',
    trigger: 'user',
    subject: '凌致',
    label: 'outcome=fail',
    trace: 'batch-1',
    windowKey: 'today',
    fromDay: null,
    toDay: null,
    limit: 300,
    showOk: false,
    ...overrides,
  };
}

describe('日志保存视图', () => {
  it('读回合法视图并保留筛选条件', () => {
    const list = readSavedViews(JSON.stringify([view()]));
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({ name: '账号切换失败', view: 'action', outcome: 'fail', limit: 300 });
  });

  it('坏 JSON、坏枚举与空名称逐条丢弃', () => {
    expect(readSavedViews('{')).toEqual([]);
    expect(readSavedViews(JSON.stringify([{ id: 'x', name: '', view: 'all', windowKey: '10m' }]))).toEqual([]);
    expect(readSavedViews(JSON.stringify([{ id: 'x', name: 'x', view: 'nope', windowKey: '10m' }]))).toEqual([]);
  });

  it('同名视图覆盖定义但保留原 id', () => {
    const first = view();
    const next = upsertSavedView([first], view({ id: 'v2', keyword: '登录' }));
    expect(next).toHaveLength(1);
    expect(next[0].id).toBe('v1');
    expect(next[0].keyword).toBe('登录');
  });

  it('新视图追加，删除按 id 精确移除', () => {
    const added = upsertSavedView([view()], view({ id: 'v2', name: '登录失败' }));
    expect(added.map((item) => item.name)).toEqual(['账号切换失败', '登录失败']);
    expect(removeSavedView(added, 'v1').map((item) => item.id)).toEqual(['v2']);
  });
});
