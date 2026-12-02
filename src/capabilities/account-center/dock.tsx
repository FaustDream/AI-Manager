// 模块切换 dock：四个模块悬浮在底部，滚动到哪都够得着。
//
// 视觉沿用样式稿的极光胶囊：半透明白底 + 背后缓慢流动的淡紫蓝极光，
// 每个入口只有一圈发丝细边，当前项靠白底与柔光区分，不再用实心灰圆。
// 用 role=tablist + aria-controls 保住键盘语义：视觉是图标，语义仍是标签。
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
    <div className="pointer-events-none fixed inset-x-0 bottom-0 z-30 flex justify-center">
      <div
        role="tablist"
        aria-label="账号中心模块"
        className="module-dock pointer-events-auto"
      >
        {ACCOUNT_MODULES.map((item, index) => {
          const on = value === item.id;
          const Icon = item.icon;
          return (
            <span key={item.id} className="flex items-center">
              {index === 1 && <span className="module-dock-sep" aria-hidden />}
              <button
                type="button"
                role="tab"
                title={item.title}
                aria-label={item.title}
                aria-selected={on}
                aria-controls={`module-panel-${item.id}`}
                onClick={() => onChange(item.id)}
                className={cn('module-dock-item', on && 'shadow-[0_0_14px_rgb(199_210_254_/_0.55)]')}
              >
                <Icon size={16} strokeWidth={1.7} />
              </button>
            </span>
          );
        })}
      </div>
    </div>
  );
}
