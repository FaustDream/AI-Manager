// 平台任务开关板的纯逻辑：只算「某一格开还是关」。
//
// 布局不再由用户拖动生成：一个任务属于哪个平台由能力表决定，用户能改的只有开关。
// 所以这里只剩翻转一格、判等与形状转换——拖拽那套跨平台搬移、空组回收、
// 落点判定的分支随之消失（搬一个「签到」到不支持签到的平台本来就没有意义）。
//
// 数据形状与后端 `StoredBoard` 一致：只带 platform / task / enabled，
// 标签、可用性都是后端按能力表推导的，前端不缓存第二份。
import type { StoredBoard, StoredGroup } from '@/lib/types';

function clone(board: StoredBoard): StoredBoard {
  return {
    version: board.version,
    groups: board.groups.map((group) => ({
      platform: group.platform,
      items: group.items.map((item) => ({ ...item })),
    })),
  };
}

/**
 * 翻转一格。分组或开关不存在时**就地补出来**，而不是静默什么都不做：
 * 旧布局可能把某个开关搬走过（历史上支持拖动），补出来才能让界面上的开关真的生效。
 */
export function toggleTask(
  source: StoredBoard,
  platform: string,
  task: string,
  enabled: boolean,
): StoredBoard {
  const board = clone(source);
  let group: StoredGroup | undefined = board.groups.find((entry) => entry.platform === platform);
  if (!group) {
    group = { platform, items: [] };
    board.groups.push(group);
  }
  const item = group.items.find((entry) => entry.task === task);
  if (item) item.enabled = enabled;
  else group.items.push({ task, enabled });
  return board;
}

/** 同一份布局是否完全一致：没有实际变化时据此跳过写盘。 */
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

/** 视图（带标签）→ 可提交的布局。页面写盘前用。 */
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
