import * as RadixDialog from '@radix-ui/react-dialog';
import type { ReactNode } from 'react';
import { X } from 'lucide-react';
import { cn } from './button';

// 模态弹窗：Radix Dialog 底座（焦点陷阱、Esc、遮罩点击、滚动锁、关闭后焦点归还）。
//
// 结构固定为「头 / 身 / 尾」三段：头尾各一条 hairline，只有中间那段滚动——
// 内容长的弹窗（技能部署、回收站）滚起来标题和按钮不动，用户不会失去位置感。
//
// 只做入场动画、不做退场：Radix 的 Presence 在关闭时会等 animationend，
// 若关闭态仍有 animationName（例如无条件挂 `dialog-in`），浮层会永久留在屏幕上。
// 所以动画一律挂 `data-[state=open]:`，关闭态立即卸载。
export function Dialog({
  open,
  title,
  subtitle,
  children,
  footer,
  actions,
  onClose,
  wide,
  xwide,
}: {
  open: boolean;
  title: string;
  /** 标题下一行小字：一句话说清「这个弹窗会对你做什么」，替代正文里的长解释 */
  subtitle?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  /** 头部动作：固定在标题右侧，切内容/滚动都不消失 */
  actions?: ReactNode;
  onClose: () => void;
  wide?: boolean;
  /** 数据表类弹窗：需要横向空间摆多列，又不至于占满整屏 */
  xwide?: boolean;
}) {
  return (
    <RadixDialog.Root
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <RadixDialog.Portal>
        <RadixDialog.Overlay className="fixed inset-0 z-40 bg-scrim backdrop-blur-[2px] data-[state=open]:animate-[fade-in_var(--dur-2)_ease-out]" />
        <RadixDialog.Content
          // 无副标题时显式给空描述，避免 Radix 的「缺少 Description」警告；标题已由 Title 关联。
          aria-describedby={subtitle ? undefined : ''}
          className={cn(
            'fixed inset-0 z-40 m-auto flex h-fit max-h-[85vh] w-[calc(100%-3rem)] flex-col overflow-hidden rounded-[24px] border border-line/60 bg-card shadow-pop',
            'data-[state=open]:animate-[dialog-in_var(--dur-2)_ease-out]',
            xwide ? 'max-w-[1040px]' : wide ? 'max-w-[560px]' : 'max-w-[420px]',
          )}
        >
          <header className="flex items-start gap-3 border-b border-line px-6 py-4">
            <div className="min-w-0 flex-1">
              <RadixDialog.Title asChild>
                <h3 className="text-lg font-semibold tracking-tight">{title}</h3>
              </RadixDialog.Title>
              {subtitle && (
                <RadixDialog.Description asChild>
                  <p className="mt-1 text-sm leading-5 text-muted">{subtitle}</p>
                </RadixDialog.Description>
              )}
            </div>
            {actions && (
              <div className="flex shrink-0 flex-wrap items-center justify-end gap-1.5 self-center">
                {actions}
              </div>
            )}
            <RadixDialog.Close asChild>
              <button
                type="button"
                aria-label="关闭"
                title="关闭（Esc）"
                className="-mt-0.5 -mr-1 grid h-7 w-7 shrink-0 cursor-pointer place-items-center rounded-full text-muted transition-colors duration-[var(--dur-1)] hover:bg-hover hover:text-fg"
              >
                <X size={16} />
              </button>
            </RadixDialog.Close>
          </header>
          {/* 纯 CSS 滚动阴影：local 渐隐层随内容滚动，scroll 阴影固定在视口边缘；
              滚到顶/底时同色渐隐层恰好盖住阴影，额外内容因此可感知且不会常驻。颜色只取令牌。 */}
          <div
            className="min-h-0 flex-1 overflow-auto overscroll-contain px-6 py-5"
            style={{
              backgroundImage: [
                'linear-gradient(var(--color-card) 30%, transparent)',
                'linear-gradient(transparent, var(--color-card) 70%)',
                'radial-gradient(farthest-side at 50% 0, color-mix(in oklab, var(--color-fg) 18%, transparent), transparent)',
                'radial-gradient(farthest-side at 50% 100%, color-mix(in oklab, var(--color-fg) 18%, transparent), transparent)',
              ].join(', '),
              backgroundSize: '100% 40px, 100% 40px, 100% 12px, 100% 12px',
              backgroundPosition: 'top, bottom, top, bottom',
              backgroundRepeat: 'no-repeat',
              backgroundAttachment: 'local, local, scroll, scroll',
            }}
          >
            {children}
          </div>
          {footer && (
            <footer className="flex flex-wrap justify-end gap-2 border-t border-line px-6 py-4">
              {footer}
            </footer>
          )}
        </RadixDialog.Content>
      </RadixDialog.Portal>
    </RadixDialog.Root>
  );
}
