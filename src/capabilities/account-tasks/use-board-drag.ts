// 任务开关板的拖拽：指针事件自实现，落点只认 data-task / data-board-group。
//
// 为什么不用 HTML5 drag：这一页跟着 2s 的账号轮询重渲染，系统拖影会和重渲染打架；
// 指针方案只在落点真正变化时 setState，拖影走 transform，开销可控。
//
// 这里只管「指针到了哪」，合法性（平台不支持、重复、空分组）全部交给 board.ts 的纯函数，
// 于是冲突判定可以单测，不必开浏览器。
import { useRef, useState } from 'react';

export type BoardDrop =
  | { kind: 'item'; platform: string; task: string; before: boolean }
  | { kind: 'group'; platform: string };

interface Options {
  disabled: boolean;
  onMoveTask: (platform: string, task: string, target: BoardDrop) => void;
  onMoveGroup: (platform: string, target: string, before: boolean) => void;
}

interface DragRef {
  kind: 'task' | 'group';
  platform: string;
  task: string;
  ghost: HTMLDivElement | null;
  raf: number;
  /** 分组拖拽的落点方向：在目标分组之前还是之后 */
  dropBefore?: boolean;
}

function makeGhost(text: string, x: number, y: number): HTMLDivElement {
  const ghost = document.createElement('div');
  ghost.textContent = text;
  ghost.style.cssText =
    'position:fixed;z-index:60;pointer-events:none;padding:4px 10px;border-radius:8px;' +
    'background:var(--color-card);border:1px solid var(--color-line-strong);' +
    'font:600 12px var(--font-sans);color:var(--color-fg);box-shadow:0 6px 16px rgb(0 0 0 / 0.18)';
  ghost.style.transform = `translate(${x + 12}px, ${y + 10}px)`;
  document.body.appendChild(ghost);
  return ghost;
}

export function useBoardDrag({ disabled, onMoveTask, onMoveGroup }: Options) {
  const [draggingTask, setDraggingTask] = useState<string | null>(null);
  const [draggingGroup, setDraggingGroup] = useState<string | null>(null);
  const [drop, setDrop] = useState<BoardDrop | null>(null);
  const ref = useRef<DragRef | null>(null);
  // 回调在拖拽开始时捕获一次即可：拖拽期间布局不会换一份
  const callbacks = useRef({ onMoveTask, onMoveGroup });
  callbacks.current = { onMoveTask, onMoveGroup };

  const begin = (
    e: React.PointerEvent,
    kind: 'task' | 'group',
    platform: string,
    task: string,
    label: string,
  ) => {
    if (e.button !== 0 || disabled) return;
    e.preventDefault();
    const ghost = makeGhost(label, e.clientX, e.clientY);
    ref.current = { kind, platform, task, ghost, raf: 0 };

    const onMove = (ev: PointerEvent) => {
      if (ref.current?.raf) return;
      ref.current!.raf = requestAnimationFrame(() => {
        if (!ref.current) return;
        ref.current.raf = 0;
        ghost.style.transform = `translate(${ev.clientX + 12}px, ${ev.clientY + 10}px)`;
        const el = document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null;

        if (ref.current.kind === 'group') {
          const box = el?.closest('[data-board-group]') as HTMLElement | null;
          const platform = box?.dataset.boardGroup;
          if (!box || !platform) return setDrop(null);
          const rect = box.getBoundingClientRect();
          const before = ev.clientY < rect.top + rect.height / 2;
          setDrop((old) =>
            old?.kind === 'group' && old.platform === platform ? old : { kind: 'group', platform },
          );
          // 分组拖拽的落点复用 group 形状；前/后由页面读取 dropBefore 计算
          ref.current!.dropBefore = before;
          return;
        }

        const card = el?.closest('[data-task]') as HTMLElement | null;
        if (card?.dataset.task && card.dataset.boardPlatform) {
          const rect = card.getBoundingClientRect();
          // 卡片横向排列：按横坐标中点判断插在左还是右
          const before = ev.clientX < rect.left + rect.width / 2;
          setDrop((old) =>
            old?.kind === 'item' && old.task === card.dataset.task && old.before === before
              ? old
              : { kind: 'item', platform: card.dataset.boardPlatform!, task: card.dataset.task!, before },
          );
          return;
        }
        const box = el?.closest('[data-board-group]') as HTMLElement | null;
        const platform = box?.dataset.boardGroup;
        setDrop(platform ? { kind: 'group', platform } : null);
      });
    };

    const onUp = () => {
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('pointerup', onUp, true);
      ghost.remove();
      const drag = ref.current;
      ref.current = null;
      setDraggingTask(null);
      setDraggingGroup(null);
      setDrop((target) => {
        if (drag && target) {
          if (drag.kind === 'task') {
            callbacks.current.onMoveTask(drag.platform, drag.task, target);
          } else if (target.kind === 'group' && target.platform !== drag.platform) {
            callbacks.current.onMoveGroup(drag.platform, target.platform, drag.dropBefore ?? false);
          }
        }
        return null;
      });
    };

    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('pointerup', onUp, true);
    if (kind === 'task') setDraggingTask(task);
    else setDraggingGroup(platform);
  };

  return {
    draggingTask,
    draggingGroup,
    drop,
    startTaskDrag: (e: React.PointerEvent, platform: string, task: string, label: string) =>
      begin(e, 'task', platform, task, label),
    startGroupDrag: (e: React.PointerEvent, platform: string, label: string) =>
      begin(e, 'group', platform, '', label),
  };
}
