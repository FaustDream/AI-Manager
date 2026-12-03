// 账号卡片上的动作条与它的两个确认框：切换登录、恢复对话。
//
// 动作都写客户端文件或打平台接口（失败要重做），所以一律先确认再执行；
// 真正调用在 page 里，这里只负责「按什么条件可点、点了之后长什么样」。
//
// 卡片是唯一的操作面：详情弹窗只读，不再放动作按钮。
// 动作按频次分两层：主按钮保留「图标 + 可见文字」，低频的收进「更多」菜单；
// 两层都紧跟在账号名那一行，不另起一排。
import { type ReactNode } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { DropdownMenu, type MenuEntry } from '@/components/ui';
import { IconMore } from '@/components/ui/icons';
import type { AccountView } from '@/lib/types';
import { webLoginUsable } from './columns';

/** 一个卡片动作。可见性由调用方决定：平台没有的功能不生成条目，不占位。 */
export interface CardAction {
  key: string;
  /** 动作名：图标条的 title/aria-label，也是文字按钮与菜单项的可见名称。 */
  label: string;
  icon: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  danger?: boolean;
  /** 正在跑这个动作：图标换成转圈，且不可重复点。 */
  busy?: boolean;
  /** 分组序号：相邻两项组号不同时画一条分隔线 / 菜单分隔线。 */
  group: number;
  /** 收进「更多」菜单：低频操作不占账号名那一行，名称在菜单里以文字出现。 */
  menu?: boolean;
}

/** 白瓷底 + 柔和跟随光晕：沿用 Button 的 sheen 机制，只把底色与光色收淡。 */
const ACTION_CLASS =
  'account-action border-transparent bg-card/90 text-fg2 shadow-sm ring-1 ring-line/70 enabled:hover:bg-card enabled:hover:text-fg enabled:hover:ring-accent/30';

/** 账号名那一行的动作区：主按钮 + 更多菜单。 */
export function CardActions({ actions }: { actions: CardAction[] }) {
  if (actions.length === 0) return null;
  const inline = actions.filter((action) => !action.menu);
  const menu = actions.filter((action) => action.menu);
  const entries: (MenuEntry | 'separator')[] = [];
  menu.forEach((action, index) => {
    if (index > 0 && menu[index - 1].group !== action.group) entries.push('separator');
    entries.push({
      key: action.key,
      label: action.label,
      icon: action.icon,
      onSelect: action.onClick,
      disabled: action.disabled,
      danger: action.danger,
    });
  });

  return (
    <div className="flex items-center gap-1">
      {inline.map((action) => (
        <Button
          key={action.key}
          size="sm"
          className={ACTION_CLASS}
          loading={action.busy}
          disabled={action.disabled}
          onClick={action.onClick}
        >
          {action.icon}
          {action.label}
        </Button>
      ))}
      {menu.length > 0 && (
        <DropdownMenu
          label="账号更多操作"
          entries={entries}
          trigger={
            <Button size="sm" className={ACTION_CLASS} loading={menu.some((action) => action.busy)}>
              <IconMore size={14} />
              更多
            </Button>
          }
        />
      )}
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
