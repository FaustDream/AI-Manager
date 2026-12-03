// 应用外壳：底部主导航（MainDock）+ 内容区 + 全局浮层。
//
// 切标签「不许白屏」的四条约定（每一条都对应一次实测踩坑）：
//   1. 页面 chunk 空闲预热 —— 点导航时模块多半已在内存里；
//   2. 切页前先 `await cap.load()`：**chunk 到位了才换页面**，没到位就继续显示
//      旧页面（不出现加载中骨架）。这样根本用不到「加载中骨架」这一幕；
//   3. 真正的切换放进 `startTransition`：React 可以被打断，也不会因为一帧没准备好
//      就把整块内容退回 fallback；
//   4. 只做入场动画（0.16s 淡入 + 上移），不做退出动画：带退场的
//      `<AnimatePresence mode="wait">` 会在退场结束后用**自己的 state** 去挂新页面，
//      那次渲染不在 transition 里，lazy 页面一挂起就退回灰条骨架——用户看到的就是
//      「切过去一片空白」。
import { useQuery } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useRef, useState, useTransition } from 'react';
import { MotionConfig, motion } from 'motion/react';
import { capabilities } from '@/app/router';
import { ToastHost, toast } from '@/components/ui/toast';
import { ConfirmHost } from '@/components/ui/confirm';
import { BackToTop } from './BackToTop';
import { cn } from '@/components/ui/button';
import { queryCmd, runCmd } from '@/lib/cmd';
import { onIdle } from '@/lib/idle';
import { CommandPalette, type PaletteItem } from './CommandPalette';
import { MainDock } from './MainDock';
import { useDesktopNotifications } from '@/lib/notify';
import { focusSession, focusSettingsTab } from '@/lib/nav';
import type { Filter, Page, SessionRow } from '@/lib/types';
import { hideSplash } from '@/lib/splash';
import { loadFont, loadTheme } from '@/lib/theme';
import {
  NAV_ORDER_KEY,
  orderItems,
  usePageToggles,
  usePersistedOrder,
} from '@/lib/ui-state';
import { Suspense } from 'react';
import { StateBlock } from '@/components/ui/form';

/**
 * 入场动画。**不从 opacity 0 起步**：0 起步意味着那一帧什么都没有，
 * 快速连点时看起来像闪一下白底。0.55 → 1 已经够表达「新内容进来了」。
 *
 * 方向：前进时从下方 6px 升上来，后退时从上方 6px 落下来。只做纵向——
 * 横向滑页在浏览器里会和「前进/后退手势」抢语义，短页面还会挤出一条横向滚动条。
 */
const PAGE_MOTION = {
  animate: { opacity: 1, y: 0 },
  transition: { duration: 0.16, ease: 'easeOut' },
} as const;
const PAGE_Y = 6;

/** 收进设置二级标签的页面：日志不占底部导航格子，跨页跳转发给设置页切标签。 */
const SETTINGS_TAB_MODULE = new Set(['logs']);

export function Shell() {
  const caps = useMemo(() => capabilities(), []);
  // 菜单顺序是显示偏好，落 localStorage；存档里没有的能力（新上线）补在末尾。
  // 排序后的清单同时供底部 dock、快捷键编号与命令面板使用，避免四处各排一套。
  const [navOrder] = usePersistedOrder(NAV_ORDER_KEY);
  // 页面开关：用户在设置里关掉的页面不占导航位置；alwaysOn（设置页）永不隐藏。
  const [hiddenPages] = usePageToggles();
  // 导航只展示非 hidden 且未被关掉的能力；hidden 的仍可被 aim:navigate 打开
  const navCaps = useMemo(
    () =>
      orderItems(
        caps.filter(
          (cap) =>
            !cap.manifest.hidden &&
            (cap.manifest.alwaysOn || !hiddenPages.has(cap.manifest.id)),
        ),
        (cap) => cap.manifest.id,
        navOrder,
      ),
    [caps, navOrder, hiddenPages],
  );
  const [active, setActive] = useState(navCaps[0]?.manifest.id ?? '');
  // 内容区跟随 `view`：它在 chunk 到位之后才更新，所以等待期间屏幕上一直是旧页面。
  // `active` 留在同步更新里，点哪个哪个立刻高亮——点完没反应比白屏还慌。
  const [view, setView] = useState(active);
  const [, startTransition] = useTransition();
  // 连点保护：只认最后一次点击，先到的回包不许把页面切回去
  const latest = useRef(active);
  // 切页方向：按 dock 中的位置判断，从下方进或从上方进
  const dir = useRef(1);

  useEffect(() => {
    void loadTheme();
    loadFont(); // 同步落地：字号只读 localStorage，不用等后端
    // 挂载完成通知后端：IPC 通道正常（ui_ready 的意义见 Rust 侧注释）
    void runCmd('ui_ready');
  }, []);

  // 桌面通知：签到完成 / 登录结果 / 凭据临期的被动提醒
  useDesktopNotifications();

  // 首屏渲染完 → 空闲时间把其余页面 chunk 逐个拉下来。
  // 一次全开等于和首屏抢带宽（dev 下一个页面是几十个模块），所以串行、每步等空闲。
  useEffect(() => {
    let cancelled = false;
    const queue = caps.filter((cap) => cap.manifest.id !== latest.current);
    const step = () => {
      if (cancelled) return;
      const cap = queue.shift();
      if (!cap) return;
      void cap.load().catch(() => {}); // 预热失败不影响使用，真点开时会再试一次
      onIdle(step);
    };
    const timer = window.setTimeout(step, 600);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [caps]);

  /**
   * 切页统一入口：**先等到 chunk，再换页面**。
   * 模块没到位时旧页面原地不动，不闪「加载中骨架」。
   */
  const go = useCallback(
    (id: string) => {
      const target = SETTINGS_TAB_MODULE.has(id) ? 'settings' : id;
      if (SETTINGS_TAB_MODULE.has(id)) focusSettingsTab('logs');
      latest.current = target;
      setActive(target);
      if (target === view) return;
      const cap = caps.find((c) => c.manifest.id === target);
      if (!cap) return;
      const fromIdx = navCaps.findIndex((c) => c.manifest.id === view);
      const toIdx = navCaps.findIndex((c) => c.manifest.id === target);
      dir.current = fromIdx >= 0 && toIdx >= 0 && toIdx < fromIdx ? -1 : 1;
      void cap
        .load()
        .then(() => {
          if (latest.current !== target) return; // 期间又点了别的导航项
          startTransition(() => setView(target));
        })
        .catch(() => {
          if (latest.current !== target) return;
          toast('页面加载失败，请刷新后重试');
        });
    },
    [caps, navCaps, view],
  );

  // 能力页之间的轻量跳转：页面只发事件，不必知道导航是怎么实现的。
  // 只在能力清单里存在的 id 生效，避免页面写错 id 时整页空白。
  useEffect(() => {
    const onNavigate = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      // 目标落在设置的二级标签时，落点按设置页算：它才是真正要加载的 chunk。
      const targetId = SETTINGS_TAB_MODULE.has(id) ? 'settings' : id;
      const cap = caps.find((item) => item.manifest.id === targetId);
      if (!cap) return;
      // 已关闭的页面不让跨页跳进去：跳进去也没有导航入口能再出来（设置页除外）
      if (!cap.manifest.alwaysOn && hiddenPages.has(targetId)) {
        toast('该功能已在设置中关闭，先到「设置 → 功能开关」打开');
        return;
      }
      go(id);
    };
    window.addEventListener('aim:navigate', onNavigate);
    return () => window.removeEventListener('aim:navigate', onNavigate);
  }, [caps, go, hiddenPages]);

  const current = caps.find((c) => c.manifest.id === view) ?? caps[0];

  // 数字键 1…N 直达对应能力页。**只在没有输入焦点、且不带修饰键时生效**：
  // 否则在搜索框里打「2」会跳页。
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      const el = document.activeElement;
      const tag = el?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (el as HTMLElement)?.isContentEditable) return;
      const at = Number(event.key);
      if (!Number.isInteger(at) || at < 1 || at > navCaps.length) return;
      event.preventDefault();
      go(navCaps[at - 1].manifest.id);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [navCaps, go]);

  // 会话快搜（Ctrl+K）：最近的 30 条进面板，命中后跳会话页并打开预览。
  // 正文级搜索在会话页（FTS）；面板只做标题级的快速定位。
  const recentSessions = useQuery<Page<SessionRow>>({
    queryKey: ['palette-sessions'],
    queryFn: () => {
      const filter: Filter = {
        source: null, account: null, project: null, state: null, q: null, origin: null,
        unnamed: false, pinned: false, hidden: false, body: null, tags: [], sort: 'last_at',
      };
      return queryCmd('session_page', { cursor: null, limit: 30, filter });
    },
    staleTime: 60_000,
  });

  const paletteItems = useMemo<PaletteItem[]>(() => {
    const pages: PaletteItem[] = navCaps.map((cap) => ({
      id: `nav:${cap.manifest.id}`,
      title: cap.manifest.title,
      group: '页面',
      run: () => go(cap.manifest.id),
    }));
    // 日志不占 dock 格子，但仍是常用排障入口：搜索里保留一条，落点是设置 → 日志。
    pages.push({
      id: 'nav:logs',
      title: '日志',
      group: '页面',
      hint: '设置 → 日志',
      run: () => go('logs'),
    });
    const actions: PaletteItem[] = [
      {
        id: 'act:round',
        title: '跑一轮签到轮询',
        group: '动作',
        hint: '会调用平台接口',
        run: async () => {
          if ((await runCmd('daily_run_now')) !== undefined) toast('已开始跑一轮每日轮询');
        },
      },
      {
        id: 'act:update',
        title: '检查更新',
        group: '动作',
        run: async () => {
          const info = await runCmd('update_check');
          if (info === undefined) return;
          toast(info.has_update ? '检测到可用更新，可在设置里查看' : '已是最新');
        },
      },
      {
        id: 'act:data',
        title: '打开数据目录',
        group: '动作',
        run: () => void runCmd('maintenance_open_data'),
      },
    ];
    const sessions: PaletteItem[] = (recentSessions.data?.items ?? []).map((row) => ({
      id: `sess:${row.kind}|${row.source_key}|${row.account}|${row.session_id}`,
      title: row.title || '（无标题）',
      group: '会话',
      hint: row.source_label,
      run: () => {
        go('sessions');
        focusSession(`${row.kind}|${row.source_key}|${row.account}|${row.session_id}`);
      },
    }));
    return [...pages, ...actions, ...sessions];
  }, [navCaps, go, recentSessions.data]);

  const openPalette = useCallback(() => window.dispatchEvent(new CustomEvent('aim:palette')), []);

  const fluid = current?.manifest.fluid ?? false;

  const content = (
    <main className="min-h-0 flex-1 overflow-auto">
      {/* 内容吃满宽度；叙事页保留 1760px 上限，避免超宽屏上文字行过长。
          pb-24 给固定底部 dock 留位置，最后一排内容不会被胶囊盖住。 */}
      <div
        className={cn(
          'w-full',
          fluid ? 'h-full px-5 pt-4 pb-24' : 'mx-auto max-w-[1760px] px-7 pt-6 pb-24',
        )}
      >
        {/* 兜底边界：只有「首屏第一页」会真的用到它——之后的切页都在 go() 里等到
            chunk 到位才换，不会走到 fallback。 */}
        <Suspense fallback={<PageSkeleton />}>
          {current ? (
            <motion.div
              key={current.manifest.id}
              className={fluid ? 'h-full' : undefined}
              initial={{ opacity: 0.55, y: dir.current * PAGE_Y }}
              animate={PAGE_MOTION.animate}
              transition={PAGE_MOTION.transition}
            >
              <current.page />
              <PageReady />
            </motion.div>
          ) : (
            <StateBlock kind="error" title="没有找到任何能力目录" />
          )}
        </Suspense>
      </div>
    </main>
  );

  return (
    <MotionConfig reducedMotion="user">
      <div className="flex h-screen overflow-hidden">
        <div className="flex min-w-0 flex-1 flex-col">{content}</div>
        <MainDock
          caps={navCaps}
          activeId={current?.manifest.id ?? ''}
          onNavigate={go}
          onPalette={openPalette}
        />

        <CommandPalette items={paletteItems} placeholder="搜索页面 / 动作 / 会话…（Esc 关闭）" />
        <BackToTop viewKey={current?.manifest.id ?? ''} />
        <ToastHost />
        <ConfirmHost />
      </div>
    </MotionConfig>
  );
}

/** 首屏页面渲染出来的信号：撤掉 index.html 里的启动画面。 */
function PageReady() {
  useEffect(() => {
    hideSplash();
  }, []);
  return null;
}

/** 首屏页面 chunk 还没到时占位：画成表格骨架，别让用户看到一片空白 + 一行小字。 */
function PageSkeleton() {
  return (
    <div className="flex flex-col gap-2.5" aria-busy="true">
      <div className="flex items-center gap-2">
        <div className="h-7 w-24 skeleton-block rounded-md bg-hover" />
        <div className="h-7 w-24 skeleton-block rounded-md bg-hover" />
        <div className="h-7 w-24 skeleton-block rounded-md bg-hover" />
      </div>
      <div className="mt-1 space-y-2">
        {Array.from({ length: 9 }).map((_, index) => (
          <div key={index} className="h-9 skeleton-block rounded-md bg-hover" />
        ))}
      </div>
    </div>
  );
}