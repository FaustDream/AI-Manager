// 模块切换 dock：账号中心的四个模块悬浮在底部，滚动到哪都够得着。
//
// 为什么放底部而不是顶部标签：顶部已经被态势带占了一行，再加一排标签等于两条
// 导航；底部浮动条贴着拇指/光标，切模块的平均位移最短（参考项目的做法）。
//
// 用 role=tablist + aria-controls 保住键盘语义：视觉是胶囊，语义仍是标签。
import { Blocks, MessagesSquare, ServerCog, Wallet } from 'lucide-react';
import { cn } from '@/components/ui/button';
import type { LucideIcon } from 'lucide-react';

export type ModuleKey = 'accounts' | 'hub' | 'sessions' | 'model-api';

export const ACCOUNT_MODULES: { id: ModuleKey; title: string; icon: LucideIcon }[] = [
  { id: 'accounts', title: '账号', icon: Wallet },
  { id: 'hub', title: '技能 MCP', icon: Blocks },
  { id: 'sessions', title: '会话', icon: MessagesSquare },
  { id: 'model-api', title: '接口反代', icon: ServerCog },
];

export function ModuleDock({
  value,
  onChange,
}: {
  value: ModuleKey;
  onChange: (key: ModuleKey) => void;
}) {
  return (
    // 固定在视口底部：页面滚动时它不跟着走，也不占流式布局的位置。
    // 内容区给 pb 留出这一条的高度（page.tsx 的 pb-20），否则最后一行会被压住。
    <div className="pointer-events-none fixed inset-x-0 bottom-5 z-30 flex justify-center">
      <div
        role="tablist"
        aria-label="账号中心模块"
        className={cn(
          'pointer-events-auto flex items-center gap-1 rounded-full p-1.5',
          'bg-card/90 shadow-pop ring-1 ring-line backdrop-blur-md',
        )}
      >
        {ACCOUNT_MODULES.map((item) => {
          const on = value === item.id;
          const Icon = item.icon;
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={on}
              aria-controls={`module-panel-${item.id}`}
              onClick={() => onChange(item.id)}
              className={cn(
                'flex cursor-pointer items-center gap-1.5 rounded-full px-3.5 py-2 text-sm',
                'transition-[background-color,color,box-shadow] duration-[var(--dur-2)]',
                on
                  ? 'bg-accent-soft font-medium text-accent shadow-card'
                  : 'text-fg2 hover:bg-hover hover:text-fg',
              )}
            >
              <Icon size={15} className={on ? 'text-accent' : 'text-muted'} />
              {item.title}
            </button>
          );
        })}
      </div>
    </div>
  );
}
