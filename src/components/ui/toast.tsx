import { create } from 'zustand';
import { AnimatePresence, motion } from 'motion/react';
import { X } from 'lucide-react';

// 全局 toast：跨页通知。文本可能多行，按 pre-wrap 渲染。
// Motion 遵守系统「减少动画」设置（MotionConfig 在 Shell 挂全局）。
//
// 分层（总纲 P0-2）：`text` 只放人话 + 下一步，`detail` 放 kind / 参数 / 原文这类
// 排障字段，默认折起。新手读第一行就够，要深挖的人点「详情」——两类读者不再互相干扰。
export interface ToastItem {
  id: number;
  text: string;
  /** 技术证据（失败时来自 failureSummary）。默认折叠，不影响正文可读性。 */
  detail?: string;
}

interface ToastStore {
  items: ToastItem[];
  push: (text: string, durationMs?: number, detail?: string) => void;
  dismiss: (id: number) => void;
}

let nextId = 1;

/** 带详情的 toast 给更长阅读时间：点开详情再读，5s 常常不够。 */
const DETAIL_TTL = 12_000;
/** 同屏上限：再多就是刷屏，最早的先让位。 */
const MAX_ITEMS = 5;

export const useToasts = create<ToastStore>((set) => ({
  items: [],
  push: (text, durationMs, detail) => {
    const id = nextId++;
    // 新的排在最前：顶部弹出时最新一条紧贴顶边落下、旧的下移让位，
    // DOM 顺序与视觉顺序一致，键盘顺着 Tab 走不会在提示之间来回跳
    set((s) => ({ items: [{ id, text, detail }, ...s.items].slice(0, MAX_ITEMS) }));
    // 导出路径这类长文本给更长的阅读时间；默认 5s 不变
    const ttl = durationMs ?? (detail ? DETAIL_TTL : 5000);
    setTimeout(() => set((s) => ({ items: s.items.filter((t) => t.id !== id) })), ttl);
  },
  dismiss: (id) => set((s) => ({ items: s.items.filter((t) => t.id !== id) })),
}));

export function toast(text: string, durationMs?: number, detail?: string): void {
  useToasts.getState().push(text, durationMs, detail);
}

export function ToastHost() {
  const items = useToasts((s) => s.items);
  return (
    // aria-live：toast 是「动作做完了没有」的唯一即时反馈，读屏必须能听到（P0-6）。
    // polite 而非 assertive：不打断用户正在读的内容。
    //
    // 全站提醒统一从顶部居中弹出。容器横跨整条顶边，所以自身不吃指针事件——
    // 否则一条提示在场时整行页面都点不动；只有提示卡片本身可点。
    <div
      className="pointer-events-none fixed inset-x-0 top-4 z-50 flex justify-center"
      role="status"
      aria-live="polite"
      aria-atomic="false"
    >
      {/* 内层列宽随最宽的一条走，其余拉伸对齐：长短不一的提示各占各宽会散成一堆 */}
      <div className="flex w-fit max-w-[min(520px,calc(100vw-2rem))] flex-col gap-2">
        <AnimatePresence initial={false}>
          {items.map((item) => (
            <motion.div
              key={item.id}
              layout
              // 从顶边落下、原路收回：来去的方向要和它挂靠的边一致
              initial={{ opacity: 0, y: -12, scale: 0.97 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: -8, transition: { duration: 0.12 } }}
              transition={{ duration: 0.16, ease: 'easeOut' }}
              // 窄窗口下不能横向溢出：宽度由上面内层列的 max-w 用 min() 夹到「视口宽减两侧留白」
              className="pointer-events-auto flex cursor-pointer items-start gap-3 rounded-xl border border-line/60 bg-card px-4 py-3 shadow-pop"
              onClick={() => useToasts.getState().dismiss(item.id)}
            >
              <div className="min-w-0 flex-1">
                {/* break-words：正文常带没有断点的路径 / 长串，pre-wrap 不会在串内折行，会冲出卡片 */}
                <div className="whitespace-pre-wrap break-words">{item.text}</div>
                {item.detail && (
                  // 展开详情不该顺手把 toast 关掉：整块卡片点击即消失，这里必须挡住冒泡
                  <details
                    className="mt-1.5 text-xs text-muted"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <summary className="cursor-pointer select-none hover:text-fg">详情</summary>
                    <pre className="mt-1 max-h-40 overflow-auto overscroll-contain whitespace-pre-wrap break-all font-mono text-xs leading-4">
                      {item.detail}
                    </pre>
                  </details>
                )}
              </div>
              {/* 卡片点哪儿都能关，但只有这个按钮进得了 Tab 序列：键盘用户同样能主动收掉 */}
              <button
                type="button"
                aria-label="关闭提示"
                className="-mt-0.5 -mr-1 grid h-6 w-6 shrink-0 cursor-pointer place-items-center rounded-full text-muted transition-colors duration-[var(--dur-1)] hover:bg-hover hover:text-fg"
                onClick={(event) => {
                  event.stopPropagation();
                  useToasts.getState().dismiss(item.id);
                }}
              >
                <X size={14} />
              </button>
            </motion.div>
          ))}
        </AnimatePresence>
      </div>
    </div>
  );
}
