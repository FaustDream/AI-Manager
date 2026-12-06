// 账号卡片上的动作条与它的两个确认框：切换登录、恢复对话。
//
// 动作都写客户端文件或打平台接口（失败要重做），所以一律先确认再执行；
// 真正调用在 page 里，这里只负责「按什么条件可点、点了之后长什么样」。
//
// 平台共有的写操作提到组头（口径见 platform-presentation.ts），卡片只留账号专属动作。
// 两处一律纯图标：读屏名走 aria-label，鼠标悬停由 Tooltip 补出动作名，不铺文字、不收「更多」。
import { type ReactNode } from 'react';
import { Button, cn } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { ICONS, IconLoading } from '@/components/ui/icons';
import { DropdownMenu, type MenuEntry, Tooltip } from '@/components/ui';
import type { AccountView } from '@/lib/types';
import { webLoginUsable } from './columns';
import type { GroupAction } from './platform-presentation';

/** 一个卡片动作。可见性由调用方决定：平台没有的功能不生成条目，不占位。 */
export interface CardAction {
  key: string;
  /** 动作名：图标按钮的 aria-label，不显示在按钮上。 */
  label: string;
  icon: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
  /** 正在跑这个动作：图标换成转圈，且不可重复点。 */
  busy?: boolean;
}

/** 冷淡风：不叠底色 / 阴影 / 光晕，只留细边与状态色变化。 */
const ACTION_CLASS =
  'account-action h-6 w-6 rounded-md border-transparent bg-transparent px-0 text-fg2 shadow-none enabled:hover:bg-hover enabled:hover:text-fg';
const GROUP_ACTION_CLASS =
  'account-action h-6 w-6 rounded-md border-line bg-transparent px-0 text-fg2 shadow-none enabled:hover:border-line-strong enabled:hover:bg-hover enabled:hover:text-fg';

const GROUP_ICONS = {
  laptop: ICONS.laptop,
  key: ICONS.key,
  link: ICONS.link,
  refresh: ICONS.refresh,
};

export interface GroupActionItem extends GroupAction {
  onClick: () => void;
  /** 组内所有账号都关掉了这类功能：按钮留着但置灰，说明为什么点不动。 */
  disabled?: boolean;
  /** 正在跑这个动作：图标换成转圈，且不可重复点。 */
  busy?: boolean;
  /** 把名称直接写在按钮上（默认只有图标）：这一组的主操作要一眼看得出是什么。 */
  labelled?: boolean;
  /** 有子项时按钮变成下拉菜单：几个相关操作收在同一个入口（如豆包的校验 / 刷新）。 */
  menu?: MenuEntry[];
}

/** 组头里带名称的按钮：尺寸与纯图标款同高，只在右侧多出名称。 */
const GROUP_ACTION_LABELLED_CLASS =
  'account-action h-6 w-auto rounded-md border-line bg-transparent px-2 text-xs text-fg2 shadow-none enabled:hover:border-line-strong enabled:hover:bg-hover enabled:hover:text-fg';

/** 平台组头的共有操作：纯图标，紧跟平台名，作用于这一组启用的账号。 */
export function GroupActions({
  actions,
  disabled,
}: {
  actions: GroupActionItem[];
  disabled: boolean;
}) {
  if (actions.length === 0) return null;
  return (
    <div className="flex items-center gap-1" data-group-actions>
      {actions.map((action) => {
        const Icon = GROUP_ICONS[action.icon];
        const off = disabled || action.disabled;
        if (action.menu) {
          return (
            <DropdownMenu
              key={action.key}
              label={action.label}
              tooltip={action.label}
              entries={action.menu.map((e) => ({ ...e, disabled: off || e.disabled }))}
              trigger={
                <Button
                  size="sm"
                  aria-label={action.label}
                  className={GROUP_ACTION_CLASS}
                  disabled={off}
                >
                  <Icon size={14} />
                </Button>
              }
            />
          );
        }
        if (action.labelled) {
          return (
            <Button
              key={action.key}
              size="sm"
              aria-label={action.label}
              aria-busy={action.busy || undefined}
              className={cn(GROUP_ACTION_LABELLED_CLASS, action.busy && 'cursor-progress opacity-100')}
              disabled={off}
              onClick={action.onClick}
            >
              {action.busy ? <IconLoading size={14} className="animate-spin" /> : <Icon size={14} />}
              {action.label}
            </Button>
          );
        }
        return (
          <Tooltip key={action.key} content={action.label}>
            <Button
              size="sm"
              aria-label={action.label}
              aria-busy={action.busy || undefined}
              // 跑动中保持满色：禁用态的降透明度会把它压成和旁边置灰按钮一样的深浅，看不出是哪一个在跑
              className={cn(GROUP_ACTION_CLASS, action.busy && 'cursor-progress opacity-100')}
              disabled={off}
              onClick={action.onClick}
            >
              {/* 转圈直接换掉图标而不是叠在旁边：按钮只有 24px 宽，两个图形会挤出去 */}
              {action.busy ? <IconLoading size={14} className="animate-spin" /> : <Icon size={14} />}
            </Button>
          </Tooltip>
        );
      })}
    </div>
  );
}

/** 账号名那一行的动作区：全部图标，不再收「更多」菜单。 */
export function CardActions({ actions }: { actions: CardAction[] }) {
  if (actions.length === 0) return null;
  return (
    <div className="flex items-center gap-1">
      {actions.map((action) => (
        <Tooltip key={action.key} content={action.label}>
          <Button
            size="sm"
            aria-label={action.label}
            className={cn(ACTION_CLASS, action.danger && 'text-bad')}
            loading={action.busy}
            disabled={action.disabled}
            onClick={action.onClick}
          >
            {action.icon}
          </Button>
        </Tooltip>
      ))}
    </div>
  );
}

export function SwitchDialog({
  target,
  switchable,
  busy,
  onClose,
  onConfirm,
}: {
  target: AccountView | null;
  /** 本机是否有这个账号完整的客户端档案；没有就只能先登录一次，确认按钮不给点 */
  switchable: boolean;
  busy: boolean;
  onClose: () => void;
  onConfirm: () => void;
}) {
  return (
    <Dialog
      open={!!target}
      title={switchable ? '切换登录' : '这个账号还切不了'}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{switchable ? '取消' : '知道了'}</Button>
          {switchable && (
            <Button variant="primary" onClick={onConfirm} loading={busy}>
              确认切换
            </Button>
          )}
        </>
      }
    >
      <div className="flex flex-col gap-2 text-sm text-muted">
        {switchable ? (
          <>
            <p className="whitespace-pre-wrap">
              会自动关闭并重启「{target?.platform_label}」客户端，并写入它的登录态文件；
              切换失败需要重新登录一次。
            </p>
            <p className="rounded-md border border-line bg-card px-2 py-1 text-fg">
              切换到：{target?.name}（{target?.platform_label}）
            </p>
            {target?.platform === 'workbuddy' && (
              <p>切换完成后会自动把该平台所有账号的历史会话关联到新账号，不需要再点「恢复对话」。</p>
            )}
          </>
        ) : target?.platform === 'workbuddy' ? (
          <>
            <p className="whitespace-pre-wrap text-fg">
              「{target?.name}」没有客户端登录态档案，因此切不过去。
            </p>
            <p className="rounded-md border border-line bg-card px-2 py-1.5">
              档案里装的是客户端那次登录签发的会话与票据，网页登录造不出来。
              在对应版本的 WorkBuddy 客户端里登录一次这个账号（添加账号 → 选 WorkBuddy →
              「启动客户端重新登录」），登录后点「我已登录，刷新凭据」保存档案，之后就能一键切换。
            </p>
            <p>
              网页登录的凭据不是白登的：{target && webLoginUsable(target)}照常可用，
              做不了的只有「切换客户端登录态」这一件。
            </p>
          </>
        ) : (
          <>
            <p className="whitespace-pre-wrap text-fg">
              「{target?.name}」没有保存客户端凭据包，因此切不过去。
            </p>
            <p className="rounded-md border border-line bg-card px-2 py-1.5">
              这个平台的切换是把整份客户端凭据包写回去。在账号卡片上点「重新授权」
              走一次浏览器登录，凭据包会随授权一起保存，之后就能切。
            </p>
          </>
        )}
      </div>
    </Dialog>
  );
}

export function RestoreDialog({
  target,
  busy,
  onClose,
  onConfirm,
}: {
  target: AccountView | null;
  busy: boolean;
  onClose: () => void;
  onConfirm: () => void;
}) {
  return (
    <Dialog
      open={!!target}
      title="恢复对话"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" onClick={onConfirm} loading={busy}>
            确认恢复
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 text-sm text-muted">
        <p className="whitespace-pre-wrap">
          把本平台所有账号的历史会话都关联到「{target?.name}」：只改会话归属引用，
          正文一个字节都不动，可重复执行，不会产生副本。
        </p>
        <p>会先关闭 WorkBuddy，写客户端库前自动备份整份库文件，完成后重新打开客户端。</p>
      </div>
    </Dialog>
  );
}
