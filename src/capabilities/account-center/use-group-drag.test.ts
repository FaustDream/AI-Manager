// 分组重排的纯算法：分组顺序本身没有存储列，它派生于账号的首次出现顺序。
// 因此「移动分组」= 把该组账号整块挪到目标组前/后，再交给 account_reorder 落库。
import { describe, expect, it } from 'vitest';
import type { AccountView } from '@/lib/types';
import { moveGroupBlock, moveGroupBy } from './use-group-drag';

const row = (iid: string, platform: string): AccountView =>
  ({ iid, platform, platform_label: platform }) as AccountView;

const rows = [
  row('wb:1', 'workbuddy'),
  row('trae:1', 'trae'),
  row('wb:2', 'workbuddy'),
  row('ima:1', 'ima'),
  row('trae:2', 'trae'),
];

describe('moveGroupBlock（分组拖到目标组前/后）', () => {
  it('把源组整块移到目标组之前，同组账号收拢到一起', () => {
    expect(moveGroupBlock(rows, 'ima', 'workbuddy', true)).toEqual([
      'ima:1',
      'wb:1',
      'wb:2',
      'trae:1',
      'trae:2',
    ]);
  });

  it('移到目标组之后', () => {
    expect(moveGroupBlock(rows, 'ima', 'trae', false)).toEqual([
      'wb:1',
      'wb:2',
      'trae:1',
      'trae:2',
      'ima:1',
    ]);
  });

  it('拖到自己身上返回 null，不写盘', () => {
    expect(moveGroupBlock(rows, 'ima', 'ima', true)).toBeNull();
  });

  it('不认识的分组键返回 null', () => {
    expect(moveGroupBlock(rows, 'ima', 'zzz', true)).toBeNull();
    expect(moveGroupBlock(rows, 'zzz', 'ima', true)).toBeNull();
  });

  it('不改动原数组', () => {
    const before = rows.map((r) => r.iid);
    moveGroupBlock(rows, 'ima', 'workbuddy', true);
    expect(rows.map((r) => r.iid)).toEqual(before);
  });
});

describe('moveGroupBy（键盘上下移分组）', () => {
  it('上移/下移一位', () => {
    expect(moveGroupBy(rows, 'trae', -1)).toEqual(['trae:1', 'trae:2', 'wb:1', 'wb:2', 'ima:1']);
    expect(moveGroupBy(rows, 'trae', 1)).toEqual(['wb:1', 'wb:2', 'ima:1', 'trae:1', 'trae:2']);
  });

  it('到边界或不认识的键返回 null', () => {
    expect(moveGroupBy(rows, 'workbuddy', -1)).toBeNull();
    expect(moveGroupBy(rows, 'ima', 1)).toBeNull();
    expect(moveGroupBy(rows, 'zzz', 1)).toBeNull();
  });

  it('WorkBuddy 国际版按 iid 后缀拆组，移动的是展示分组而不是 platform 字段', () => {
    const mixed = [row('wb:1', 'workbuddy'), row('wb:2@intl', 'workbuddy')];
    expect(moveGroupBy(mixed, 'workbuddy_intl', -1)).toEqual(['wb:2@intl', 'wb:1']);
  });
});
