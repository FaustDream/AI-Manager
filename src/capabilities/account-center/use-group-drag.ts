// 分组拖动排序：与 use-row-drag 同一套指针方案，但拖的是整个分组块。
//
// 分组没有独立的顺序存储列——它的次序派生于账号首次出现的顺序。
// 所以移动分组 = 把该组账号整块挪到目标组前/后，产出展平后的 iids，
// 交给调用方走 account_reorder 一次事务落库。不引入第二份顺序状态。
import { useRef, useState } from 'react';
import type { AccountView } from '@/lib/types';
import { groupAccounts } from './platform-presentation';

export interface GroupDropTarget {
  key: string;
  before: boolean;
}

/** 键盘上移/下移分组：与拖拽共用同一条 account_reorder 落库路径。 */
export function moveGroupBy(
  rows: AccountView[],
  key: string,
  delta: number,
): string[] | null {
  // 分组键必须走 groupAccounts 的同一口径：WorkBuddy 国际版按 iid 后缀拆组，
  // 直接用 platform 会把国内/国际当成一组，键盘移动国际版时找不到落点。
  const keys = groupAccounts(rows).map((g) => g.key);
  const from = keys.indexOf(key);
  if (from < 0) return null;
  const to = from + delta;
  if (to < 0 || to >= keys.length) return null;
  keys.splice(from, 1);
  keys.splice(to, 0, key);
  return flattenByKeys(rows, keys);
}

/** 把源组整块移到目标组之前/之后，返回展平后的 iid 顺序。 */
export function moveGroupBlock(
  rows: AccountView[],
  source: string,
  target: string,
  before: boolean,
): string[] | null {
  if (source === target) return null;
  const groups = groupAccounts(rows);
  const keys = groups.map((g) => g.key);
  const from = keys.indexOf(source);
  if (from < 0 || !keys.includes(target)) return null;
  keys.splice(from, 1);
  const at = keys.indexOf(target);
  keys.splice(before ? at : at + 1, 0, source);
  return flattenByKeys(rows, keys);
}

/** 按给定组顺序展平 iids；组内保留传入顺序（即账号自己的排序结果）。 */
function flattenByKeys(rows: AccountView[], keys: string[]): string[] {
  const byKey = new Map(groupAccounts(rows).map((g) => [g.key, g.rows]));
  return keys.flatMap((key) => (byKey.get(key) ?? []).map((r) => r.iid));
}

export function useGroupDrag(
  rows: AccountView[],
  busy: string | null,
  commit: (iids: string[]) => Promise<void>,
) {
  const [dragging, setDragging] = useState<string | null>(null);
  const [dropAt, setDropAt] = useState<GroupDropTarget | null>(null);
  const dragRef = useRef<{
    key: string;
    label: string;
    ghost: HTMLDivElement | null;
    lastKey: string;
    raf: number;
  } | null>(null);
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const commitRef = useRef(commit);
  commitRef.current = commit;

  const startDrag = (e: React.PointerEvent, key: string, label: string) => {
    if (e.button !== 0 || busy) return;
    e.preventDefault();
    const ghost = document.createElement('div');
    ghost.textContent = label;
    ghost.style.cssText =
      'position:fixed;z-index:61;pointer-events:none;padding:4px 12px;border-radius:var(--radius-sm);' +
      'background:var(--color-card);border:1px solid var(--color-line-strong);' +
      'font:600 12px var(--font-sans);color:var(--color-fg);box-shadow:var(--shadow-card-hover)';
    const move = (e: PointerEvent) => {
      ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 8}px)`;
    };
    ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 8}px)`;
    document.body.appendChild(ghost);
    window.addEventListener('pointermove', move, true);
    dragRef.current = { key, label, ghost, lastKey: key, raf: 0 };

    const onMove = (ev: PointerEvent) => {
      if (dragRef.current?.raf) return;
      dragRef.current!.raf = requestAnimationFrame(() => {
        dragRef.current!.raf = 0;
        // 分组块是纵向排列的 section，用 data-group 标记；按纵坐标中点判前后
        const section = (ev.target as HTMLElement)?.closest?.('[data-group]') as HTMLElement | null;
        if (!section) return;
        const key2 = section.dataset.group!;
        const rect = section.getBoundingClientRect();
        const before = ev.clientY - rect.top < rect.height / 2;
        setDropAt((old) =>
          old?.key === key2 && old.before === before ? old : { key: key2, before },
        );
        dragRef.current!.lastKey = key2;
      });
    };

    const onUp = () => {
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('pointerup', onUp, true);
      dragRef.current?.ghost?.remove();
      const drag = dragRef.current;
      dragRef.current = null;
      setDragging(null);
      setDropAt((drop) => {
        if (drag && drop) {
          const ids = moveGroupBlock(rowsRef.current, drag.key, drop.key, drop.before);
          if (ids) void commitRef.current(ids);
        }
        return null;
      });
    };

    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('pointerup', onUp, true);
    setDragging(key);
  };

  return { dragging, dropAt, startDrag };
}
