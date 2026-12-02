// 柔和现代版式：页头 → 工具条 → 列表/模块 → 底部模块胶囊。
// 它同时是未注册主题的回落骨架：新主题落地前先保证页面结构完整。
import type { AccountCenterSlots } from './types';

export function SoftAccountLayout({ slots }: { slots: AccountCenterSlots }) {
  return (
    <div data-skin="soft" className="mx-auto flex w-full max-w-[1760px] flex-col gap-4 pb-20">
      {slots.header}
      {slots.toolbar}
      <div className="flex min-w-0 flex-col gap-4">{slots.content}</div>
      {slots.moduleNav}
    </div>
  );
}
