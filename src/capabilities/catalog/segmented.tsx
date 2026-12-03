// 媒体资料库页内的分段控件：共享组件不开放局部外观，这里只在本能力目录内复用一套胶囊样式。
// 选中项用白底小阴影从灰底容器里抬起来，未选中项保持透明，避免一排按钮各自抢注意力。
import type { LucideIcon } from 'lucide-react';
import { Button, cn } from '@/components/ui';

export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string; icon?: LucideIcon; disabled?: boolean }[];
  onChange: (next: T) => void;
}) {
  return (
    <div
      role="group"
      aria-label={label}
      className="inline-flex items-center gap-1 rounded-full bg-bg/60 p-1"
    >
      {options.map((option) => {
        const active = option.value === value;
        const Icon = option.icon;
        return (
          <Button
            key={option.value}
            type="button"
            size="sm"
            variant="ghost"
            aria-pressed={active}
            disabled={option.disabled}
            onClick={() => onChange(option.value)}
            className={cn(
              'h-6 rounded-full px-2.5 text-sm',
              active &&
                'bg-card text-fg shadow-[0_1px_2px_rgba(15,23,42,.08)] enabled:hover:bg-card',
            )}
          >
            {Icon && <Icon size={16} aria-hidden />}
            {option.label}
          </Button>
        );
      })}
    </div>
  );
}
