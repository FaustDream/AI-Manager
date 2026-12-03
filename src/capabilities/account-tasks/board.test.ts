// 任务开关板纯逻辑：翻转一格、判等与形状转换。
// 这些分支决定「界面上拨一下，盘上写的到底是不是那一格」，必须脱离浏览器钉死。
import { describe, expect, it } from 'vitest';
import type { StoredBoard } from '@/lib/types';
import { sameBoard, toggleTask, toStored } from './board';

function board(): StoredBoard {
  return {
    version: 1,
    groups: [
      {
        platform: 'workbuddy',
        items: [
          { task: 'checkin', enabled: true },
          { task: 'credits', enabled: false },
          { task: 'status', enabled: true },
          { task: 'travel', enabled: false },
        ],
      },
      {
        platform: 'qoder',
        items: [
          { task: 'checkin', enabled: true },
          { task: 'credits', enabled: true },
        ],
      },
    ],
  };
}

function tasks(source: StoredBoard, platform: string): string[] {
  return source.groups.find((group) => group.platform === platform)?.items.map((item) => item.task) ?? [];
}

describe('toggleTask', () => {
  it('只改目标格，不影响顺序与别的开关', () => {
    const next = toggleTask(board(), 'workbuddy', 'credits', true);
    expect(next.groups[0].items.map((item) => item.enabled)).toEqual([true, true, true, false]);
    expect(tasks(next, 'workbuddy')).toEqual(['checkin', 'credits', 'status', 'travel']);
    // 另一个平台原样不动
    expect(tasks(next, 'qoder')).toEqual(['checkin', 'credits']);
  });

  it('同名任务在多个平台都有开关时，只动指定平台那一个', () => {
    // 两个平台的「签到」都是开着的：关掉 Qoder 的签到不该连国内版一起关
    const next = toggleTask(board(), 'qoder', 'checkin', false);
    expect(next.groups[1].items[0].enabled).toBe(false);
    expect(next.groups[0].items[0].enabled).toBe(true);
  });

  it('旧布局里被搬走的开关就地补回来：界面上的开关必须真的能生效', () => {
    const source = board();
    // 历史上支持拖动：国内版的积分被搬到别的平台后，这里就没有这一项了
    source.groups[0].items = source.groups[0].items.filter((item) => item.task !== 'credits');
    const next = toggleTask(source, 'workbuddy', 'credits', false);
    expect(tasks(next, 'workbuddy')).toEqual(['checkin', 'status', 'travel', 'credits']);
    expect(next.groups[0].items.find((item) => item.task === 'credits')?.enabled).toBe(false);
  });

  it('分组整个不见了也能补出来，不静默丢弃这次操作', () => {
    const source = board();
    source.groups = source.groups.filter((group) => group.platform !== 'qoder');
    const next = toggleTask(source, 'qoder', 'checkin', false);
    expect(tasks(next, 'qoder')).toEqual(['checkin']);
    expect(next.groups[1].items[0].enabled).toBe(false);
  });

  it('不修改传入的布局（写盘失败回退时原状态还在）', () => {
    const source = board();
    const before = JSON.stringify(source);
    toggleTask(source, 'workbuddy', 'status', false);
    expect(JSON.stringify(source)).toBe(before);
  });
});

describe('sameBoard', () => {
  it('内容一致时判等为真，界面据此跳过写盘', () => {
    expect(sameBoard(board(), board())).toBe(true);
    expect(sameBoard(board(), toStored(board()))).toBe(true);
  });

  it('任何一格、任何顺序变化都判为不等', () => {
    expect(sameBoard(board(), toggleTask(board(), 'workbuddy', 'credits', true))).toBe(false);
    const reordered = board();
    reordered.groups.reverse();
    expect(sameBoard(board(), reordered)).toBe(false);
  });
});

describe('toStored', () => {
  it('视图转可提交布局时只保留平台 / 任务 / 开关', () => {
    const view = {
      version: 3,
      groups: [
        {
          platform: 'workbuddy',
          label: 'WorkBuddy 国内版',
          items: [{ task: 'checkin', enabled: true, extra: 'x' }],
        },
      ],
    };
    expect(toStored(view as never)).toEqual({
      version: 3,
      groups: [{ platform: 'workbuddy', items: [{ task: 'checkin', enabled: true }] }],
    });
  });
});
