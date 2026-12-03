// 全局主导航：底部胶囊按功能分组，组间细线分隔。
// 顶栏已移除——页面切换、搜索、日志和退出都从这一处进入；Ctrl+K 仍可打开搜索面板。
import { useCallback, useMemo, useState } from 'react';
import type { LucideIcon } from 'lucide-react';
import type { Capability } from '@/app/router';
import { cn } from '@/components/ui/button';
import { confirmAction } from '@/components/ui/confirm';
import { Tooltip } from '@/components/ui/tooltip';
import { runCmd } from '@/lib/cmd';
import { navIcon } from './nav-icons';

type DockItem = {
  id: string;
  title: string;
  icon: LucideIcon;
  active: boolean;
  run: () => void;
};

type DockGroup = {
  key: string;
  /** 组序取组内最小 manifest.order，和菜单排序同一份来源。 */
  order: number;
  items: DockItem[];
};

export function MainDock({
  caps,
  activeId,
  onNavigate,
  onPalette,
}: {
  caps: Capability[];
  activeId: string;
  onNavigate: (id: string) => void;
  onPalette: () => void;
}) {
  const [quit, setQuit] = useState(false);
  const [quitting, setQuitting] = useState(false);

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

  const settingsGroup = caps.find((cap) => cap.manifest.id === 'settings')?.manifest.group ?? '设置';

  const groups = useMemo(() => {
    const byKey = new Map<string, DockGroup>();
    for (const cap of caps) {
      const key = cap.manifest.group;
      const group = byKey.get(key) ?? { key, order: cap.manifest.order, items: [] };
      group.order = Math.min(group.order, cap.manifest.order);
      group.items.push({
        id: cap.manifest.id,
        title: cap.manifest.title,
        icon: navIcon(cap.manifest.id),
        active: activeId === cap.manifest.id,
        run: () => onNavigate(cap.manifest.id),
      });
      byKey.set(key, group);
    }
    // 搜索 / 日志 / 退出不是能力页，但和设置同属运行与配置这一组。
    const settings = byKey.get(settingsGroup) ?? {
      key: settingsGroup,
      order: Number.MAX_SAFE_INTEGER,
      items: [],
    };
    settings.items.push(
      { id: 'search', title: '搜索（Ctrl+K）', icon: navIcon('search'), active: false, run: onPalette },
      { id: 'logs', title: '日志', icon: navIcon('logs'), active: false, run: () => onNavigate('logs') },
      { id: 'quit', title: '关闭系统', icon: navIcon('quit'), active: false, run: () => void doQuit() },
    );
    byKey.set(settingsGroup, settings);
    return Array.from(byKey.values()).sort((a, b) => a.order - b.order);
  }, [caps, activeId, onNavigate, onPalette, doQuit, settingsGroup]);

  return (
    <>
      <div className="pointer-events-none fixed inset-x-0 bottom-0 z-30 flex justify-center">
        <nav aria-label="主导航" className="module-dock pointer-events-auto">
          {groups.map((group, at) => (
            <div key={group.key} className="flex shrink-0 items-center gap-1.5">
              {at > 0 && <span className="module-dock-sep" aria-hidden />}
              {group.items.map((item) => {
                const Icon = item.icon;
                const quittingItem = item.id === 'quit' && quitting;
                return (
                  <Tooltip key={item.id} content={item.title} side="top">
                    <button
                      type="button"
                      title={item.title}
                      aria-label={item.title}
                      aria-current={item.active ? 'page' : undefined}
                      aria-busy={quittingItem || undefined}
                      disabled={quittingItem}
                      onClick={item.run}
                      className={cn(
                        'module-dock-item',
                        item.active && 'shadow-[0_0_14px_rgb(199_210_254_/_0.55)]',
                      )}
                    >
                      <Icon size={16} strokeWidth={1.7} />
                    </button>
                  </Tooltip>
                );
              })}
            </div>
          ))}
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
