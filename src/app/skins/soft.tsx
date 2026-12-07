// 柔和现代版式：页头（仅操作区） → 账号列表。
// 它同时是未注册主题的回落骨架：新主题落地前先保证页面结构完整。
import type { AccountCenterSlots } from './types';

export function SoftAccountLayout({ slots }: { slots: AccountCenterSlots }) {
  return (
    // 末尾留约一个 dock 的高度，最后一张卡与底部导航之间保持明显空隙
    <div data-skin="soft" className="mx-auto flex w-full max-w-[1760px] flex-col gap-4 pb-28">
      {slots.header}
      <div className="flex min-w-0 flex-col gap-4">{slots.content}</div>
    </div>
  );
}
