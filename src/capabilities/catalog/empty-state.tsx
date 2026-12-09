import type { LucideIcon } from 'lucide-react';
import { Button } from '@/components/ui';

/**
 * 空状态统一骨架：图标 / 标题 / 说明 / 行动入口四段。
 * 排版与 StateBlock 对齐，但图标可换、行动入口是明确的主按钮，
 * 避免各页空态只剩标题和一句说明、用户不知道下一步做什么。
 */
export function EmptyState({ icon: Icon, title, description, action }: {
  icon: LucideIcon;
  title: string;
  description?: string;
  action?: { label: string; onClick: () => void };
}) {
  return (
    <div className="view-enter flex flex-col items-center gap-2 px-6 py-10 text-center">
      <span className="grid h-10 w-10 place-items-center rounded-full border border-line bg-sunken text-muted">
        <Icon size={18} aria-hidden />
      </span>
      <p className="text-sm font-medium text-fg2">{title}</p>
      {description && <p className="max-w-[52ch] text-xs leading-5 text-muted">{description}</p>}
      {action && (
        <div className="mt-1 flex flex-wrap items-center justify-center gap-2">
          <Button type="button" size="sm" variant="soft" onClick={action.onClick}>{action.label}</Button>
        </div>
      )}
    </div>
  );
}
