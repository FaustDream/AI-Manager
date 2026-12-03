// 全局主导航：底部胶囊按 macOS Dock 的方式工作——悬停邻近放大，按住图标拖动时
// 两侧让位、松手落位，顺序持久化到「导航顺序」这一份偏好里。
//
// 顺序真源只有 `NAV_ORDER_KEY`：Shell 用它排能力清单（同时影响命令面板与快捷键编号），
// 这里用它排 Dock 全部图标（含搜索 / 日志 / 退出）。新增能力不写存档会自然排在末尾，
// 存档里下线的能力被忽略，不需要迁移。
import { Fragment, useCallback, useMemo, useRef, useState } from 'react';
import type { LucideIcon } from 'lucide-react';
import type { Capability } from '@/app/router';
import { cn } from '@/components/ui/button';
import { confirmAction } from '@/components/ui/confirm';
import { Tooltip } from '@/components/ui/tooltip';
import { runCmd } from '@/lib/cmd';
import { trackSheen } from '@/lib/sheen';
import { orderItems, reorderIds } from '@/lib/ui-state';
import { navIcon } from './nav-icons';
import { dockScale, dockShift, dropIndex } from './dock-motion';

type DockItem = {
  id: string;
  title: string;
  icon: LucideIcon;
  active: boolean;
  /** 展示分组：相邻两组之间画一条竖线；拖动排序仍按整条 Dock 走同一份偏好。 */
  group: string;
  run: () => void;
};

interface DragState {
  id: string;
  x: number;
  y: number;
  started: boolean;
  ghost: HTMLDivElement | null;
}

export function MainDock({
  caps,
  activeId,
  onNavigate,
  onPalette,
  order,
  onOrderChange,
}: {
  caps: Capability[];
  activeId: string;
  onNavigate: (id: string) => void;
  onPalette: () => void;
  order: readonly string[];
  onOrderChange: (next: string[]) => void;
}) {
  const [quit, setQuit] = useState(false);
  const [quitting, setQuitting] = useState(false);
  const [hover, setHover] = useState<string | null>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  const [drop, setDrop] = useState<{ id: string; before: boolean } | null>(null);
  const [step, setStep] = useState(44);
  const dragRef = useRef<DragState | null>(null);
  const dropRef = useRef<{ id: string; before: boolean } | null>(null);
  // 拖完 pointerup 会紧跟一次 click：不该顺手打开刚拖到的那个页面
  const suppressClick = useRef(false);

  const doQuit = useCallback(async () => {
    const ok = await confirmAction({
      title: '退出 AI Manager',
      message: '退出后后端进程结束，定时签到与自动任务都会停止。\n确定退出吗？',
      danger: true,
      okText: '退出',
    });
    if (!ok) return;
    setQuitting(true);
    // 正常回包是 null；后端退得太快连回包都断了也视为已经退出，不弹错误 toast。
    await runCmd('app_quit', undefined, { onError: () => setQuit(true) });
    setQuitting(false);
    setQuit(true);
  }, []);

  // 能力页 + 三个非能力的系统入口，拉平后一起排序：Dock 上没有「固定区」，
  // 否则用户拖过去的图标会在下一次渲染被弹回原组。
  const items = useMemo(() => {
    const list: DockItem[] = caps.map((cap) => ({
      id: cap.manifest.id,
      title: cap.manifest.title,
      icon: navIcon(cap.manifest.id),
      active: activeId === cap.manifest.id,
      group: cap.manifest.group,
      run: () => onNavigate(cap.manifest.id),
    }));
    list.push(
      {
        id: 'search',
        title: '搜索（Ctrl+K）',
        icon: navIcon('search'),
        active: false,
        group: '设置',
        run: onPalette,
      },
      {
        id: 'quit',
        title: '关闭系统',
        icon: navIcon('quit'),
        active: false,
        group: '设置',
        run: () => void doQuit(),
      },
    );
    return orderItems(list, (item) => item.id, order);
  }, [caps, activeId, onNavigate, onPalette, doQuit, order]);

  // 每组的第一项前面画竖线。顺序被用户改过也不重复画线：只认当前序列的分组切换。
  const groupStarts = useMemo(
    () =>
      new Set(
        items
          .filter((item, index) => index === 0 || items[index - 1].group !== item.group)
          .map((item) => item.id),
      ),
    [items],
  );

  const ids = useMemo(() => items.map((item) => item.id), [items]);
  const hoverIndex = hover ? ids.indexOf(hover) : -1;
  const to = dropIndex(ids, dragging, drop?.id ?? null, drop?.before ?? false);
  const from = dragging ? ids.indexOf(dragging) : -1;

  /** 落点语义与 `reorderIds` 一致：插到目标之前或之后。 */
  const move = useCallback(
    (id: string, target: string, before: boolean) => {
      const next = reorderIds(ids, id, target, before);
      if (next) onOrderChange(next);
    },
    [ids, onOrderChange],
  );

  /** 键盘微调：Alt+← / Alt+→，与拖拽走同一条顺序写入路径。 */
  const moveBy = (id: string, delta: number) => {
    const at = ids.indexOf(id);
    const to = at + delta;
    if (at < 0 || to < 0 || to >= ids.length) return;
    move(id, ids[to], delta < 0);
  };

  const startDrag = (event: React.PointerEvent, id: string) => {
    if (event.button !== 0 || quitting) return;
    const button = event.currentTarget as HTMLButtonElement;
    // 一个位宽 = 图标宽 + gap；窄屏下按钮变小，这里按实际尺寸取，不让位动画不跳动
    const rect = button.getBoundingClientRect();
    const gap = parseFloat(getComputedStyle(button.parentElement ?? button).gap) || 6;
    setStep(rect.width + gap);

    const state: DragState = { id, x: event.clientX, y: event.clientY, started: false, ghost: null };
    dragRef.current = state;

    const cleanup = () => {
      window.removeEventListener('pointermove', onMove, true);
      window.removeEventListener('pointerup', onUp, true);
      window.removeEventListener('pointercancel', onUp, true);
      state.ghost?.remove();
      dragRef.current = null;
      dropRef.current = null;
      setDragging(null);
      setDrop(null);
    };

    const onMove = (ev: PointerEvent) => {
      if (dragRef.current !== state) return;
      if (!state.started) {
        if (Math.hypot(ev.clientX - state.x, ev.clientY - state.y) < 5) return;
        state.started = true;
        // 拖影只放图标本身：文字提示会在 Dock 上方跟着跑，反而挡住落点
        const ghost = document.createElement('div');
        ghost.className = 'module-dock-item module-dock-ghost';
        ghost.innerHTML = button.innerHTML;
        document.body.appendChild(ghost);
        state.ghost = ghost;
        setDragging(id);
      }
      state.ghost!.style.transform = `translate(${ev.clientX}px, ${ev.clientY}px) scale(1.16)`;

      const el = document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null;
      const target = el?.closest('[data-dock-id]') as HTMLElement | null;
      const targetId = target?.dataset.dockId;
      if (!targetId || targetId === id) {
        dropRef.current = null;
        setDrop(null);
        return;
      }
      const box = target!.getBoundingClientRect();
      const next = { id: targetId, before: ev.clientX < box.left + box.width / 2 };
      if (dropRef.current?.id === next.id && dropRef.current.before === next.before) return;
      dropRef.current = next;
      setDrop(next);
    };

    const onUp = () => {
      if (dragRef.current !== state) return;
      const target = dropRef.current;
      const dragged = state.started;
      cleanup();
      if (!dragged) return;
      suppressClick.current = true;
      window.setTimeout(() => {
        suppressClick.current = false;
      }, 0);
      if (target) move(id, target.id, target.before);
    };

    window.addEventListener('pointermove', onMove, true);
    window.addEventListener('pointerup', onUp, true);
    window.addEventListener('pointercancel', onUp, true);
  };

  return (
    <>
      <div className="pointer-events-none fixed inset-x-0 bottom-0 z-30 flex justify-center">
        <nav
          aria-label="主导航：拖动图标排序，Alt+方向键也可调整"
          className="module-dock pointer-events-auto"
          onPointerLeave={() => setHover(null)}
        >
          {items.map((item, index) => {
            const Icon = item.icon;
            const quittingItem = item.id === 'quit' && quitting;
            const scale = dockScale(index, hoverIndex) + (item.active ? 0.05 : 0);
            const lift = (scale - 1) * 12;
            return (
              <Fragment key={item.id}>
              {groupStarts.has(item.id) && index > 0 && (
                <span className="module-dock-sep" aria-hidden />
              )}
              <Tooltip content={item.title} side="top">
                <button
                  type="button"
                  data-dock-id={item.id}
                  aria-label={item.title}
                  aria-current={item.active ? 'page' : undefined}
                  aria-busy={quittingItem || undefined}
                  disabled={quittingItem}
                  onPointerEnter={() => setHover(item.id)}
                  onPointerMove={(event) => trackSheen(event.currentTarget, event)}
                  onPointerDown={(event) => startDrag(event, item.id)}
                  onKeyDown={(event) => {
                    if (!event.altKey || (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight')) return;
                    event.preventDefault();
                    moveBy(item.id, event.key === 'ArrowLeft' ? -1 : 1);
                  }}
                  onClick={() => {
                    if (suppressClick.current) {
                      suppressClick.current = false;
                      return;
                    }
                    item.run();
                  }}
                  className={cn(
                    'module-dock-item sheen-glow',
                    dragging === item.id && 'module-dock-item-dragging',
                    item.active && 'shadow-[0_0_14px_rgb(199_210_254_/_0.55)]',
                  )}
                  style={{
                    transform: `translate(${dockShift(index, from, to, step)}px, ${-lift}px) scale(${scale})`,
                  }}
                >
                  <Icon size={16} strokeWidth={1.7} />
                </button>
              </Tooltip>
              </Fragment>
            );
          })}
        </nav>
      </div>
      {quit && (
        <div className="fixed inset-0 z-50 flex flex-col items-center justify-center gap-3 bg-bg/95 px-6 text-center backdrop-blur-sm">
          <p className="text-base font-semibold text-fg">AI Manager 已退出</p>
          <p className="text-sm text-muted">
            后端进程已结束，定时任务不再运行。可以关闭此页面；
            需要再用时从托盘启动器（或双击 start.cmd）重新启动。
          </p>
        </div>
      )}
    </>
  );
}
