// 任务开关板纯逻辑：移动冲突、空分组、排序与开关状态。
// 这些分支是拖拽里最容易出错的部分（跨平台、重复、边界），必须脱离浏览器钉死。
import { describe, expect, it } from 'vitest';
import type { StoredBoard } from '@/lib/types';
import { moveGroup, moveGroupTo, moveTask, sameBoard, toggleTask, toStored, type BoardContext } from './board';

const ctx: BoardContext = {
  support: {
    checkin: ['workbuddy', 'qoder'],
    credits: ['workbuddy', 'qoder', 'zcode'],
    travel: ['workbuddy'],
    status: ['workbuddy', 'qoder'],
  },
  platformLabels: { workbuddy: 'WorkBuddy 国内版', qoder: 'Qoder CN', zcode: 'ZCode' },
  taskLabels: { checkin: '签到', credits: '积分刷新', travel: '猫猫旅行', status: '账号状态刷新' },
};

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

function tasks(board: StoredBoard, platform: string): string[] {
  return board.groups.find((group) => group.platform === platform)?.items.map((item) => item.task) ?? [];
}

describe('moveTask', () => {
  it('跨平台移动后，开关状态跟着走，原分组少一项', () => {
    const out = moveTask(board(), 'workbuddy', 'status', { kind: 'group', platform: 'qoder' }, ctx);
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(tasks(out.board, 'workbuddy')).toEqual(['checkin', 'credits', 'travel']);
    expect(tasks(out.board, 'qoder')).toEqual(['checkin', 'credits', 'status']);
    const moved = out.board.groups[1].items.find((item) => item.task === 'status');
    expect(moved?.enabled).toBe(true);
  });

  it('平台不支持时拒绝移动，并说明是哪个平台', () => {
    const out = moveTask(board(), 'workbuddy', 'travel', { kind: 'group', platform: 'qoder' }, ctx);
    expect(out).toEqual({
      ok: false,
      reason: '「Qoder CN」不支持「猫猫旅行」，开关不能放到这个平台',
    });
  });

  it('目标平台已有同名开关时合并成一个，不会出现两个总闸', () => {
    const out = moveTask(board(), 'workbuddy', 'checkin', { kind: 'group', platform: 'qoder' }, ctx);
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    const qoder = out.board.groups.find((group) => group.platform === 'qoder');
    expect(qoder?.items.filter((item) => item.task === 'checkin')).toHaveLength(1);
    // 合并后只剩一个「签到」，排在被拖入的位置（末尾）
    expect(qoder?.items.map((item) => item.task)).toEqual(['credits', 'checkin']);
    expect(tasks(out.board, 'workbuddy')).toEqual(['credits', 'status', 'travel']);
  });

  it('组内向前拖动时落点按「移除之后」的下标计算，不会错位', () => {
    const out = moveTask(
      board(),
      'workbuddy',
      'status',
      { kind: 'item', platform: 'workbuddy', task: 'checkin', before: true },
      ctx,
    );
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(tasks(out.board, 'workbuddy')).toEqual(['status', 'checkin', 'credits', 'travel']);
  });

  it('组内向后拖动落在目标之后', () => {
    const out = moveTask(
      board(),
      'workbuddy',
      'checkin',
      { kind: 'item', platform: 'workbuddy', task: 'status', before: false },
      ctx,
    );
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(tasks(out.board, 'workbuddy')).toEqual(['credits', 'status', 'checkin', 'travel']);
  });

  it('落在分组空白处 = 追加到末尾', () => {
    const out = moveTask(
      board(),
      'workbuddy',
      'checkin',
      { kind: 'group', platform: 'workbuddy' },
      ctx,
    );
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(tasks(out.board, 'workbuddy')).toEqual(['credits', 'status', 'travel', 'checkin']);
  });

  it('移走最后一个开关后，空分组被移除并回报给界面', () => {
    const source = board();
    // 国内版先没有积分开关，ZCode 只剩这一个：移动后 ZCode 分组应当整组消失
    source.groups[0].items = source.groups[0].items.filter((item) => item.task !== 'credits');
    source.groups.push({ platform: 'zcode', items: [{ task: 'credits', enabled: true }] });
    const out = moveTask(source, 'zcode', 'credits', { kind: 'group', platform: 'workbuddy' }, ctx);
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(out.removedGroups).toEqual(['zcode']);
    expect(out.board.groups.map((group) => group.platform)).toEqual(['workbuddy', 'qoder']);
    expect(tasks(out.board, 'workbuddy')).toContain('credits');
    expect(tasks(out.board, 'qoder')).toEqual(['checkin', 'credits']);
  });

  it('同名任务在多个平台都有开关时，只动来源平台那一个', () => {
    // 只按任务键找会命中第一个平台：拖走 ZCode 的积分不该把别的平台的积分搬走
    const source = board();
    source.groups[0].items = source.groups[0].items.filter((item) => item.task !== 'credits');
    source.groups.push({ platform: 'zcode', items: [{ task: 'credits', enabled: false }] });
    const out = moveTask(source, 'zcode', 'credits', { kind: 'group', platform: 'workbuddy' }, ctx);
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    // 搬过来的是 ZCode 那个（关闭状态），不是 Qoder 那个（开启状态）
    expect(
      out.board.groups[0].items.find((item) => item.task === 'credits')?.enabled,
    ).toBe(false);
    expect(tasks(out.board, 'qoder')).toEqual(['checkin', 'credits']);
  });

  it('拖到自己身上算没有位移，不报错', () => {
    const source = board();
    const out = moveTask(
      source,
      'workbuddy',
      'credits',
      { kind: 'item', platform: 'workbuddy', task: 'credits', before: true },
      ctx,
    );
    expect(out.ok).toBe(true);
    if (!out.ok) return;
    expect(out.board).toEqual(source);
  });

  it('目标分组不存在时报错，而不是凭空建一个', () => {
    const out = moveTask(board(), 'workbuddy', 'checkin', { kind: 'group', platform: 'zcode' }, ctx);
    expect(out.ok).toBe(false);
    if (out.ok) return;
    expect(out.reason).toContain('不存在');
  });

  it('找不到任务时报错，界面据此提示重试', () => {
    const out = moveTask(board(), 'workbuddy', 'nope', { kind: 'group', platform: 'qoder' }, ctx);
    expect(out.ok).toBe(false);
  });

  it('不修改传入的布局（拖拽取消时原状态还在）', () => {
    const source = board();
    const before = JSON.stringify(source);
    moveTask(source, 'workbuddy', 'status', { kind: 'group', platform: 'qoder' }, ctx);
    expect(JSON.stringify(source)).toBe(before);
  });
});

describe('moveGroup', () => {
  it('上移 / 下移分组', () => {
    const down = moveGroup(board(), 'workbuddy', 1);
    expect(down?.groups.map((group) => group.platform)).toEqual(['qoder', 'workbuddy']);
    const up = down ? moveGroup(down, 'workbuddy', -1) : null;
    expect(up?.groups.map((group) => group.platform)).toEqual(['workbuddy', 'qoder']);
  });

  it('到边界返回 null：调用方不该为一次无效按键写盘', () => {
    expect(moveGroup(board(), 'workbuddy', -1)).toBeNull();
    expect(moveGroup(board(), 'qoder', 1)).toBeNull();
    expect(moveGroup(board(), 'missing', 1)).toBeNull();
  });

  it('拖到另一个分组的前 / 后', () => {
    const out = moveGroupTo(board(), 'qoder', 'workbuddy', true);
    expect(out?.groups.map((group) => group.platform)).toEqual(['qoder', 'workbuddy']);
    const back = out ? moveGroupTo(out, 'workbuddy', 'qoder', false) : null;
    expect(back?.groups.map((group) => group.platform)).toEqual(['qoder', 'workbuddy']);
    expect(moveGroupTo(board(), 'qoder', 'qoder', true)).toBeNull();
    expect(moveGroupTo(board(), 'qoder', 'missing', true)).toBeNull();
  });
});

describe('toggleTask / sameBoard / toStored', () => {
  it('只改目标格，不影响顺序与别的开关', () => {
    const next = toggleTask(board(), 'workbuddy', 'credits', true);
    expect(next.groups[0].items.map((item) => item.enabled)).toEqual([true, true, true, false]);
    expect(tasks(next, 'workbuddy')).toEqual(['checkin', 'credits', 'status', 'travel']);
  });

  it('同一份布局判等：拖拽没有实际位移时跳过写盘', () => {
    expect(sameBoard(board(), board())).toBe(true);
    expect(sameBoard(board(), toggleTask(board(), 'workbuddy', 'credits', true))).toBe(false);
    expect(sameBoard(board(), moveGroup(board(), 'workbuddy', 1) ?? board())).toBe(false);
  });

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
