// 平台任务开关板的纯逻辑：移动、排序、开关状态都只在这里算。
//
// 页面只负责「拖到了哪里」，落点是否合法、移动后哪个分组空了，全由这里判定——
// 拖拽最容易出错的部分（跨平台、重复、空组）因此可以脱离浏览器单测。
//
// 数据形状与后端 `StoredBoard` 一致：只带 platform / task / enabled 与顺序，
// 标签、可用性都是后端按能力表推导的，前端不缓存第二份。
import type { StoredBoard, StoredGroup } from '@/lib/types';

/** 拖拽落点：落在某个开关上（前/后半区）或落在分组空白处（追加到末尾）。 */
export type DropTarget =
  | { kind: 'item'; platform: string; task: string; before: boolean }
  | { kind: 'group'; platform: string };

export interface BoardContext {
  /** 任务 → 支持它的平台（来自后端 support 字段） */
  support: Record<string, readonly string[]>;
  platformLabels: Record<string, string>;
  taskLabels: Record<string, string>;
}

export type MoveOutcome =
  | { ok: true; board: StoredBoard; removedGroups: string[] }
  | { ok: false; reason: string };

function clone(board: StoredBoard): StoredBoard {
  return {
    version: board.version,
    groups: board.groups.map((group) => ({
      platform: group.platform,
      items: group.items.map((item) => ({ ...item })),
    })),
  };
}

function groupOf(board: StoredBoard, platform: string): StoredGroup | undefined {
  return board.groups.find((group) => group.platform === platform);
}

/**
 * 定位一个开关。**必须带平台**：同一个任务在多个平台上都有开关，
 * 只按任务键找会命中第一个平台，把「拖走 A 平台的签到」变成「重排 B 平台的签到」。
 */
function locate(
  board: StoredBoard,
  platform: string,
  task: string,
): { group: StoredGroup; index: number } | null {
  const group = board.groups.find((entry) => entry.platform === platform);
  if (!group) return null;
  const index = group.items.findIndex((item) => item.task === task);
  return index >= 0 ? { group, index } : null;
}

function dropEmptyGroups(board: StoredBoard): string[] {
  const removed = board.groups.filter((group) => group.items.length === 0).map((g) => g.platform);
  board.groups = board.groups.filter((group) => group.items.length > 0);
  return removed;
}

/**
 * 移动一个开关。`task` 是任务键，落点决定它去哪个平台、排在第几位。
 *
 * 冲突一律返回原因而不是「尽量猜」：把签到悄悄放进不支持签到的平台，用户只会看到
 * 一个点了没反应的开关。没有实际位移时同样按成功返回（调用方据此跳过写盘）。
 */
export function moveTask(
  source: StoredBoard,
  fromPlatform: string,
  task: string,
  target: DropTarget,
  ctx: BoardContext,
): MoveOutcome {
  const board = clone(source);
  // 拖到自己身上 = 没有位移：返回成功让调用方按「没变化」跳过写盘
  if (target.kind === 'item' && target.platform === fromPlatform && target.task === task) {
    return { ok: true, board, removedGroups: [] };
  }
  const from = locate(board, fromPlatform, task);
  if (!from) {
    return { ok: false, reason: '找不到这个开关，可能已被其他操作移走' };
  }
  const platform = target.platform;
  const platformLabel = ctx.platformLabels[platform] ?? platform;
  const taskLabel = ctx.taskLabels[task] ?? task;
  // 开关状态在移动过程中必须原样带走：移动的是位置，不是「开还是关」
  const enabled = from.group.items[from.index].enabled;

  const destination = groupOf(board, platform);
  if (!destination) {
    return { ok: false, reason: `目标分组「${platformLabel}」不存在` };
  }
  const supported = ctx.support[task] ?? [];
  if (!supported.includes(platform)) {
    return {
      ok: false,
      reason: `「${platformLabel}」不支持「${taskLabel}」，开关不能放到这个平台`,
    };
  }
  // 先摘掉再插入：目标下标必须在「移除之后」的数组上计算，否则同组内向前拖会差一位
  from.group.items.splice(from.index, 1);
  const item = { task, enabled };

  let at = destination.items.length;
  if (target.kind === 'item') {
    const index = destination.items.findIndex((entry) => entry.task === target.task);
    if (index < 0) {
      return { ok: false, reason: '落点开关已不在这个分组里，请重试' };
    }
    at = target.before ? index : index + 1;
  }
  // 目标平台已经有同名开关：合并成一个（一个任务在一个平台上只有一个总闸）。
  // 保留被拖动这一个的状态与落点——用户拖的是「这一格」，不是另造一格。
  const existing = destination.items.findIndex((entry) => entry.task === task);
  if (existing >= 0) {
    destination.items.splice(existing, 1);
    if (existing < at) at -= 1;
  }
  destination.items.splice(at, 0, item);

  const removedGroups = dropEmptyGroups(board);
  return { ok: true, board, removedGroups };
}

/** 分组上移/下移（键盘与拖拽共用同一份顺序计算）。到边界返回 null，不白写一次盘。 */
export function moveGroup(source: StoredBoard, platform: string, delta: number): StoredBoard | null {
  const from = source.groups.findIndex((group) => group.platform === platform);
  if (from < 0) return null;
  const to = from + delta;
  if (to < 0 || to >= source.groups.length) return null;
  const board = clone(source);
  const [moved] = board.groups.splice(from, 1);
  board.groups.splice(to, 0, moved);
  return board;
}

/** 把分组拖到另一个分组的前/后。落点是自己或找不到目标时返回 null。 */
export function moveGroupTo(
  source: StoredBoard,
  platform: string,
  target: string,
  before: boolean,
): StoredBoard | null {
  if (platform === target) return null;
  const board = clone(source);
  const from = board.groups.findIndex((group) => group.platform === platform);
  if (from < 0) return null;
  const [moved] = board.groups.splice(from, 1);
  const at = board.groups.findIndex((group) => group.platform === target);
  if (at < 0) return null;
  board.groups.splice(before ? at : at + 1, 0, moved);
  return board;
}

/** 开关状态：只改这一格，顺序与分组不动。 */
export function toggleTask(
  source: StoredBoard,
  platform: string,
  task: string,
  enabled: boolean,
): StoredBoard {
  const board = clone(source);
  const item = groupOf(board, platform)?.items.find((entry) => entry.task === task);
  if (item) item.enabled = enabled;
  return board;
}

/** 同一份布局是否完全一致：拖拽没有实际位移时据此跳过写盘。 */
export function sameBoard(a: StoredBoard, b: StoredBoard): boolean {
  if (a.groups.length !== b.groups.length) return false;
  return a.groups.every((group, index) => {
    const other = b.groups[index];
    if (!other || other.platform !== group.platform) return false;
    if (other.items.length !== group.items.length) return false;
    return group.items.every((item, at) => {
      const peer = other.items[at];
      return peer.task === item.task && peer.enabled === item.enabled;
    });
  });
}

/** 视图（带标签）→ 可提交的布局。页面切换/保存时用。 */
export function toStored(board: {
  version: number;
  groups: ReadonlyArray<{ platform: string; items: ReadonlyArray<{ task: string; enabled: boolean }> }>;
}): StoredBoard {
  return {
    version: board.version,
    groups: board.groups.map((group) => ({
      platform: group.platform,
      items: group.items.map((item) => ({ task: item.task, enabled: item.enabled })),
    })),
  };
}
