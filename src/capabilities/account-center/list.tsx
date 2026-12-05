// 账号列表（非表格）：按平台分组，每组可有自己的展示版式。
//
// 为什么不用 table：这个页面每天的动作是「扫一眼哪个号要处理」，表头 + 边框 + 列宽
// 把注意力分给了结构本身。平台分组把同类账号收在一起，组头说清这一组的积分口径，
// 组内既可以是行列表，也可以是卡片（额度型平台）。
// 字段数据仍来自 columns.ts：格式化、健康装饰与排序口径只有一份，不另写一套。
//
// **组头 + 卡片是操作面**：平台共有的写操作（重扫 / 领取）放组头，
// 针对单个账号的切换 / 恢复 / 重新授权 / 启停 / 删除收在卡片名一行的图标区，详情弹窗只读。
import { useEffect, useMemo, useState } from 'react';
import { useQueries } from '@tanstack/react-query';
import { cn } from '@/components/ui/button';
import { SkeletonBlock } from '@/components/ui/form';
import { Switch, Tooltip } from '@/components/ui';
import { ICONS, IconCopy, IconLoading, type IconName } from '@/components/ui/icons';
import { toast } from '@/components/ui/toast';
import type { CapabilityCheck } from '@/lib/capabilities';
import { errMsg, queryCmd } from '@/lib/cmd';
import { listen } from '@/lib/events';
import { featurePlatform } from '@/lib/features';
import { daysUntil, fmtDay } from '@/lib/format';
import { errText } from '@/lib/ipc';
import type { AccountView, EffectiveTask, ModelFreeQuota } from '@/lib/types';
import {
  CardActions,
  GroupActions,
  type CardAction,
  type GroupActionItem,
} from './actions';
import { COLUMNS, WEB_LOGIN_SOURCE, type Cell } from './columns';
import {
  gateUsable,
  gateVisible,
  groupAccounts,
  groupActionsFor,
  type AccountGroup,
  type FeatureGateView,
  type GroupActionKey,
} from './platform-presentation';
import {
  FREE_QUOTA_MODELS,
  QUOTA_NO_SOURCE_TOAST,
  QUOTA_POLL_MS,
  quotaLeft,
  quotaPayloadToLiveMap,
  quotaStatusText,
} from './quota-presentation';

type Badge = { text: string; tone: 'ok' | 'muted' };

const TONE_TEXT: Record<string, string> = {
  ok: 'text-ok',
  warn: 'text-warn',
  bad: 'text-bad',
  muted: 'text-muted',
};

/* 状态色统一从令牌派生：浅底 + 同色描边，扫读时靠形状/图标而不只靠颜色。 */
const TONE_SURFACE: Record<string, string> = {
  ok: 'bg-ok/10 text-ok ring-ok/20',
  warn: 'bg-warn/10 text-warn ring-warn/20',
  bad: 'bg-bad/10 text-bad ring-bad/20',
  muted: 'bg-hover text-fg2 ring-line',
};

/**
 * 卡片指标格：标签在上、结论在下，等分铺满一行。
 *
 * 没有结论（也没有签到开关）的格子整块不渲染，剩下的自然撑满宽度；
 * 不留「—」占位，因为空值本身不是这条账号要传达的信息。
 */
function Metric({
  label,
  value,
  tone,
  emphasis,
  extra,
  className,
}: {
  label: string;
  value?: string | null;
  tone?: Cell['tone'];
  /** 数值型字段放大一号：扫读时先看数字，再看说明 */
  emphasis?: boolean;
  /** 右上角的小控件（签到参与开关） */
  extra?: React.ReactNode;
  className?: string;
}) {
  if (!value && !extra) return null;
  return (
    <div
      className={cn(
        'min-w-0 flex-1 rounded-lg bg-card/70 px-2.5 py-1.5 ring-1 ring-inset ring-line/70',
        className,
      )}
    >
      <div className="flex min-w-0 items-center gap-1">
        <span className="truncate text-[11px] leading-none text-muted">{label}</span>
        <span className="flex-1" />
        {extra}
      </div>
      <div
        className={cn(
          'mt-1.5 truncate tabular-nums leading-none',
          emphasis ? 'text-base font-semibold tracking-tight' : 'text-xs font-medium',
          TONE_TEXT[tone ?? ''] ?? 'text-fg',
        )}
        title={value ?? undefined}
      >
        {value}
      </div>
    </div>
  );
}

/** 签到结论的文字面：只回答「今天签没签」，不再显示下次可签时刻。 */
function checkinText(cell?: Cell): string | undefined {
  if (!cell) return undefined;
  if (cell.text) return cell.text;
  if (cell.tone === 'ok') return '已签到';
  if (cell.tone === 'warn') return '未签到';
  // 没有 tone 也没有文字 = 这个平台没有签到玩法（列定义里已整格留空），不占位
  return cell.tone === 'muted' ? '待查询' : undefined;
}

function CellText({
  cell,
  strong,
  onOpen,
  openLabel,
}: {
  cell: Cell;
  /** 数值型字段放大一号：扫读时先看数字，再看说明 */
  strong?: boolean;
  onOpen?: () => void;
  openLabel?: string;
}) {
  const Icon = cell.icon ? ICONS[cell.icon as IconName] : null;
  return (
    <span className={cn('block min-w-0', TONE_TEXT[cell.tone ?? ''])}>
      <span className="flex min-w-0 items-center gap-1.5 leading-tight">
        {Icon && <Icon size={13} className="shrink-0" />}
        {cell.text &&
          (onOpen ? (
            <button
              type="button"
              onClick={onOpen}
              aria-label={openLabel}
              className="min-w-0 cursor-pointer truncate text-left underline-offset-2 transition-colors duration-[var(--dur-1)] hover:text-accent hover:underline"
            >
              {cell.text}
            </button>
          ) : (
            <span className={cn('truncate', strong && 'text-lg font-semibold tabular-nums')}>
              {cell.text}
            </span>
          ))}
      </span>
      {cell.sub && <span className="block truncate text-xs leading-tight text-muted">{cell.sub}</span>}
    </span>
  );
}

/**
 * UID 复制：按需取一次（列表载荷不带 uid），点一下复制，悬浮给气泡说明。
 *
 * 不在挂载时给每张卡发一次请求——那会把「打开页面」变成 N 次读库；
 * 也不在卡片上铺开 UID 文本，它属于「用到才看」的元信息。
 */
function UidButton({ iid, name }: { iid: string; name: string }) {
  const [busy, setBusy] = useState(false);
  const copy = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const uid = await queryCmd('account_uid', { iid });
      if (!uid) return;
      await navigator.clipboard.writeText(uid);
      toast(`已复制「${name}」的 UID`);
    } catch (e) {
      toast(`UID 读取失败：${errText(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Tooltip content={'复制 UID\n把账号 ID 复制到剪贴板'}>
      <button
        type="button"
        onClick={() => void copy()}
        aria-label={`复制「${name}」的 UID`}
        className="flex h-6 w-6 shrink-0 items-center justify-center rounded-sm text-muted transition-colors duration-[var(--dur-1)] hover:bg-hover hover:text-accent"
      >
        {busy ? <IconLoading size={13} className="animate-spin" /> : <IconCopy size={13} />}
      </button>
    </Tooltip>
  );
}

export interface CardHandlers {
  onSwitch: (row: AccountView) => void;
  onSwitchIde: (row: AccountView) => void;
  onSwitchIdea: (row: AccountView) => void;
  onRestore: (row: AccountView) => void;
  onToggleEnabled: (row: AccountView) => void;
  onDelete: (row: AccountView) => void;
  /** 参与 / 退出自动签到（账号级开关） */
  onToggleCheckin: (row: AccountView) => void;
  /** 重新授权针对单个账号：开通浏览器登录的平台才画 */
  onReauth: (row: AccountView) => void;
  /** 平台行操作：作用于这一组所有启用的账号 */
  onGroupRenew: (group: AccountGroup) => void;
  onGroupClaim: (group: AccountGroup) => void;
}

export interface AccountListProps {
  rows: AccountView[];
  selected: string | null;
  onSelect: (iid: string) => void;
  currentSet: Set<string>;
  switchableSet: Set<string>;
  /** 当前账号 / 可切换两份查询都已成功：只有此时才敢说「仅网页登录」 */
  canJudgeSwitch: boolean;
  featureOn: (platform: string, feature: string) => boolean;
  /** 这家平台实际具备的能力，卡片按钮只按它生成 */
  capability: CapabilityCheck;
  canSwitch: (row: AccountView) => boolean;
  canRestore: (row: AccountView) => boolean;
  canSwitchIde: (row: AccountView) => boolean;
  canSwitchIdea: (row: AccountView) => boolean;
  /** 每个账号每项自动任务的最终生效结果：卡片的「参与签到」开关读它 */
  effective?: Record<string, Record<string, EffectiveTask>>;
  /** 功能开关：平台总闸控组头按钮是否显示，账号开关控该账号能否使用（置灰） */
  featureGates?: FeatureGateView;
  queryErrors: Record<string, string>;
  /** 正在跑的动作键（形如 `checkin:<iid>`）；同时只允许一个动作 */
  busyKey: string | null;
  switchingIid: string | null;
  switchedIid: string | null;
  dragging: string | null;
  dropAt: { iid: string; before: boolean } | null;
  startDrag: (event: React.PointerEvent<HTMLButtonElement>, iid: string) => void;
  moveRow: (iid: string, delta: number) => void;
  /** 分组块拖拽：与账号拖拽同一条落库路径，但落点按 data-group 判定 */
  groupDragging: string | null;
  groupDropAt: { key: string; before: boolean } | null;
  startGroupDrag: (
    event: React.PointerEvent<HTMLButtonElement>,
    key: string,
    label: string,
  ) => void;
  moveGroup: (key: string, delta: number) => void;
  handlers: CardHandlers;
  loading: boolean;
}

function groupBadge(row: AccountView, props: AccountListProps): Badge | undefined {
  const isCurrent = props.currentSet.has(row.iid);
  if (isCurrent) {
    return { text: '当前登录', tone: 'ok' };
  }
  if (
    row.platform === 'workbuddy' &&
    props.canJudgeSwitch &&
    props.canSwitch(row) &&
    !props.switchableSet.has(row.iid) &&
    row.source === WEB_LOGIN_SOURCE
  ) {
    return { text: '仅网页登录', tone: 'muted' };
  }
  return undefined;
}

function BadgeView({ badge }: { badge?: Badge }) {
  if (!badge) return null;
  return (
    <span
      className={cn(
        'shrink-0 rounded-full px-2 py-1 text-xs font-medium leading-none ring-1 ring-inset',
        TONE_SURFACE[badge.tone],
      )}
    >
      {badge.text}
    </span>
  );
}

function DragHandle({
  row,
  props,
}: {
  row: AccountView;
  props: AccountListProps;
}) {
  return (
    <button
      type="button"
      className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/0 transition-colors duration-[var(--dur-1)] hover:text-muted group-hover:text-muted"
      onPointerDown={(e) => props.startDrag(e, row.iid)}
      onKeyDown={(e) => {
        if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
        e.preventDefault();
        props.moveRow(row.iid, e.key === 'ArrowUp' ? -1 : 1);
      }}
      style={{ touchAction: 'none' }}
      aria-label={`调整「${row.name}」的顺序：拖动，或按 Alt+↑ / Alt+↓`}
    >
      ⠿
    </button>
  );
}

function GroupHeader({ group, props }: { group: AccountGroup; props: AccountListProps }) {
  const dragging = props.groupDragging === group.key;
  const dropBefore = props.groupDropAt?.key === group.key && props.groupDropAt.before;
  const dropAfter = props.groupDropAt?.key === group.key && !props.groupDropAt.before;
  const handlers: Record<GroupActionKey, (target: AccountGroup) => void> = {
    renew: props.handlers.onGroupRenew,
    claim: props.handlers.onGroupClaim,
  };
  const hasEnabled = group.rows.some((row) => row.enabled);
  // 平台总闸关掉 = 这一类入口在这个平台不再显示；账号开关全关 = 按钮还在但置灰不可点。
  const platformGate = (key: GroupActionKey) => gateVisible(props.featureGates, group.key, key);
  const rowGate = (key: GroupActionKey, iid: string) => gateUsable(props.featureGates, iid, key);
  const actions: GroupActionItem[] = groupActionsFor(
    group.key,
    props.capability,
    hasEnabled,
  )
    .filter((action) => platformGate(action.key))
    .map((action) => {
      const disabled = !group.rows.some((row) => row.enabled && rowGate(action.key, row.iid));
      const item: GroupActionItem = {
        ...action,
        disabled,
        onClick: () => handlers[action.key](group),
      };
      return item;
    });
  return (
    <div
      className={cn(
        'flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg px-1 pb-2 pt-1 transition-opacity duration-[var(--dur-1)]',
        dragging && 'opacity-40',
        (dropBefore || dropAfter) && 'bg-accent-soft/40',
      )}
      style={
        dropBefore
          ? { boxShadow: 'inset 0 2px 0 var(--color-accent)' }
          : dropAfter
            ? { boxShadow: 'inset 0 -2px 0 var(--color-accent)' }
            : undefined
      }
    >
      <button
        type="button"
        className="cursor-grab select-none rounded-sm px-0.5 text-xs text-muted/40 transition-colors duration-[var(--dur-1)] hover:text-muted focus-visible:text-muted"
        onPointerDown={(e) => props.startGroupDrag(e, group.key, group.label)}
        onKeyDown={(e) => {
          if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
          e.preventDefault();
          props.moveGroup(group.key, e.key === 'ArrowUp' ? -1 : 1);
        }}
        style={{ touchAction: 'none' }}
        aria-label={`调整「${group.label}」分组的位置：拖动，或按 Alt+↑ / Alt+↓`}
      >
        ⠿
      </button>
      <span className={cn('h-2 w-2 shrink-0 rounded-full', group.presentation.dot)} aria-hidden />
      <h2 className="text-md font-semibold tracking-tight text-fg">{group.label}</h2>
      <GroupActions actions={actions} disabled={!!props.busyKey} />
      <span className="text-xs tabular-nums text-muted">{group.rows.length} 个账号</span>
      <span className="mx-1 h-3 w-px bg-line" aria-hidden />
      <span className="text-xs text-muted">{group.presentation.creditLabel}</span>
    </div>
  );
}

/**
 * 额度型平台的配额进度条：每个模型一条，剩余越少越警示。
 * 进度条自带流光，是为了让「正在消耗」这件事在扫读时更显眼，
 * 而不是一排静态色块；数值仍以「剩 X%」为准，动画不承载信息。
 */
function QuotaBars({ quota }: { quota: Record<string, number> }) {
  const items = Object.entries(quota);
  if (items.length === 0) {
    return <span className="text-xs text-muted">还没有配额数据，点「刷新积分」拉一次</span>;
  }
  return (
    <div className="flex flex-col gap-1.5">
      {items.map(([name, used]) => {
        const left = Math.max(0, Math.min(100, 100 - used));
        const tone = left <= 10 ? 'bad' : left <= 30 ? 'warn' : 'ok';
        return (
          <div key={name} className="min-w-0">
            <div className="flex items-baseline justify-between gap-2 text-xs leading-tight">
              <span className="truncate text-fg2">{name}</span>
              <span className="shrink-0 tabular-nums text-muted">剩 {left.toFixed(0)}%</span>
            </div>
            <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-line">
              <div
                className={cn('quota-bar h-full rounded-full', `quota-bar-${tone}`)}
                style={{ width: `${left}%` }}
              />
            </div>
          </div>
        );
      })}
    </div>
  );
}

/**
 * Token 有效期：只给「完整凭据 + 平台可写回」的账号显示。
 * 与凭据到期分开读——这里只认 token 自带的 exp，刷新也只是重扫客户端取最新值。
 */
function tokenState(token: { value: number | null | undefined; error: boolean }): {
  text: string;
  tone: Cell['tone'];
} {
  const expiry = token.value;
  const days = daysUntil(expiry ?? null);
  const text = token.error
    ? 'Token 待查询'
    : expiry === undefined
      ? 'Token 读取中'
      : expiry === null
        ? 'Token 无到期'
        : days === null
          ? `Token ${fmtDay(expiry)}`
          : days < 0
            ? `Token 已过期 ${Math.abs(days)} 天`
            : `Token 剩 ${days} 天`;
  const tone: Cell['tone'] =
    token.error || (days !== null && days >= 0 && days <= 3)
      ? 'warn'
      : days !== null && days < 0
        ? 'bad'
        : 'muted';
  return { text, tone };
}

/**
 * 一张卡片的动作清单：只留账号专属的切换 / 恢复与常驻的启停 / 删除图标。
 * 平台共有的写操作已经提到组头，卡片不再重复摆一遍。
 */
function cardActions(row: AccountView, props: AccountListProps): CardAction[] {
  const h = props.handlers;
  const isCurrent = props.currentSet.has(row.iid);
  const busyOf = (key: string) => props.busyKey === `${key}:${row.iid}`;
  const actions: CardAction[] = [];
  const capable = (feature: string) => props.capability(platformOf(row), feature);

  // 当前登录 / 没档案时「切换」没有可执行的语义，不画点不动的按钮
  if (capable('switch') && props.canSwitch(row) && row.has_secret && !isCurrent) {
    actions.push({
      key: 'switch',
      label: '切换登录',
      icon: <ICONS.switch size={15} />,
      disabled: !!props.busyKey,
      busy: busyOf('switch'),
      onClick: () => h.onSwitch(row),
    });
  }
  if (capable('switch_ide') && props.canSwitchIde(row)) {
    actions.push({
      key: 'switch-ide',
      label: '切换 CodeBuddy IDE 登录',
      icon: <ICONS.ide size={15} />,
      disabled: !!props.busyKey,
      busy: busyOf('switch-software'),
      onClick: () => h.onSwitchIde(row),
    });
  }
  if (capable('switch_idea') && props.canSwitchIdea(row)) {
    actions.push({
      key: 'switch-idea',
      label: '切换 IDEA 插件登录',
      icon: <ICONS.plugin size={15} />,
      disabled: !!props.busyKey,
      busy: busyOf('switch-idea'),
      onClick: () => h.onSwitchIdea(row),
    });
  }
  // 恢复历史会话只对当前登录的账号有意义
  if (capable('restore') && props.canRestore(row) && isCurrent) {
    actions.push({
      key: 'restore',
      label: '恢复历史会话',
      icon: <ICONS.history size={15} />,
      disabled: !!props.busyKey,
      onClick: () => h.onRestore(row),
    });
  }
  // 重新授权补的是这一个账号的凭据：平台总闸控显隐，账号开关控这个号能不能点。
  if (
    capable('login') &&
    gateVisible(props.featureGates, platformOf(row), 'reauth') &&
    row.enabled
  ) {
    actions.push({
      key: 'reauth',
      label: '重新授权',
      icon: <ICONS.link size={15} />,
      disabled: !!props.busyKey || !gateUsable(props.featureGates, row.iid, 'reauth'),
      onClick: () => h.onReauth(row),
    });
  }
  // 共有操作已提到组头：卡片只留账号专属动作，加上常驻的启停 / 删除图标。
  actions.push({
    key: 'power',
    label: row.enabled ? '停用账号' : '启用账号',
    icon: <ICONS.power size={15} />,
    disabled: !!props.busyKey,
    busy: busyOf('enabled'),
    onClick: () => h.onToggleEnabled(row),
  });
  actions.push({
    key: 'delete',
    label: '删除账号',
    icon: <ICONS.delete size={15} />,
    danger: true,
    disabled: !!props.busyKey,
    onClick: () => h.onDelete(row),
  });
  return actions;
}

/** 平台键：WorkBuddy 国际版走 workbuddy_intl（与 featurePlatform 同一口径）。 */
function platformOf(row: AccountView): string {
  return featurePlatform(row.platform, row.iid);
}

function rowState(row: AccountView, props: AccountListProps) {
  const isDragging = props.dragging === row.iid;
  const dropBefore = props.dropAt?.iid === row.iid && props.dropAt.before;
  const dropAfter = props.dropAt?.iid === row.iid && !props.dropAt.before;
  const selectedRow = props.selected === row.iid;
  const dim = !row.enabled;
  return {
    isDragging,
    dropBefore,
    dropAfter,
    selectedRow,
    dim,
    dropStyle:
      dropBefore
        ? { boxShadow: 'inset 0 2px 0 var(--color-accent)' }
        : dropAfter
          ? { boxShadow: 'inset 0 -2px 0 var(--color-accent)' }
          : undefined,
  };
}

export function AccountList(props: AccountListProps) {
  const { rows, loading } = props;

  // 列定义只取一次：cell 是纯函数，取值不产生副作用
  const byKey = useMemo(() => new Map(COLUMNS.map((col) => [col.key, col])), []);
  const groups = useMemo(() => groupAccounts(rows), [rows]);
  // 只对可切换账号读 token 的 exp；与详情共用同一个查询键，刷新后一起失效。
  const tokenQueries = useQueries({
    queries: rows.map((row) => ({
      queryKey: ['token-expiry', row.iid],
      queryFn: () => queryCmd('account_token_expiry', { iid: row.iid }),
      enabled: row.login?.switchable === true,
      staleTime: 30_000,
      retry: false,
    })),
  });
  const tokenExpiryOf = (
    iid: string,
  ): { value: number | null | undefined; error: boolean } => {
    const at = rows.findIndex((row) => row.iid === iid);
    const query = tokenQueries[at];
    if (!query) return { value: undefined, error: false };
    // 命令没注册（后端未重启）会进 error；真正的「平台未提供」是 data === null。
    return { value: query.data ?? null, error: query.isError };
  };
  // 模型免费额度按账号 uid 过滤本机会话；只对 WorkBuddy 账号发请求，
  // 其它平台不查也不显示（后端同样按 platform 拒绝，双保险）。
  // 额度只在真实对话时变化，而客户端每次对话都会把读数写进本地会话记录；
  // 这里轮询的是那份快照（零消耗），不是发对话探测，所以可以自动定时刷新。
  // 页面切到后台时 react-query 默认暂停轮询，不打扰用户。
  const quotaQueries = useQueries({
    queries: rows.map((row) => ({
      queryKey: ['model-free-quota', row.iid],
      queryFn: () => queryCmd('model_free_quota', { iid: row.iid }),
      enabled: row.platform === 'workbuddy' && row.enabled,
      staleTime: QUOTA_POLL_MS,
      refetchInterval: QUOTA_POLL_MS,
      retry: false,
    })),
  });
  const freeQuotaOf = (iid: string): ModelFreeQuota[] => {
    const at = rows.findIndex((row) => row.iid === iid);
    const snapshot = quotaQueries[at]?.data ?? [];
    const byLabel = new Map<string, ModelFreeQuota>();
    for (const item of snapshot) byLabel.set(item.label, item);
    // 实时探测结果优先；本地快照只作参考，不能覆盖服务端刚下发的值。
    // 国内版本地快照为空，刷新拿到的读数必须自己占一行，否则永远显示不出来。
    for (const { probeModel } of FREE_QUOTA_MODELS) {
      const live = liveQuotas[`${iid}|${probeModel}`];
      if (live) byLabel.set(live.label, live);
    }
    return [...byLabel.values()];
  };
  // 实时额度探测：挂载时取一次让首屏有读数，此后不再定时发会话——
  // 刷新改由后端定时任务通过 quota:refreshed 推送，前端不自开探测消耗额度。
  // 每个账号 × 每个模型一条查询；失败交给 react-query 静默处理（retry:false），
  // 不弹 toast 打扰——只有用户主动点刷新时才给「平台未提供」提示。
  const liveTargets = useMemo(
    () =>
      rows
        .filter((row) => row.platform === 'workbuddy' && row.enabled)
        .flatMap((row) => FREE_QUOTA_MODELS.map((m) => ({ iid: row.iid, model: m.probeModel }))),
    [rows],
  );
  const liveQueries = useQueries({
    queries: liveTargets.map((t) => ({
      queryKey: ['model-free-quota-live', t.iid, t.model],
      queryFn: () => queryCmd('model_free_quota_refresh', { iid: t.iid, model: t.model }),
      // staleTime 拉满并关掉聚焦重取，切走再回来也不会偷偷再探测一次。
      staleTime: Infinity,
      refetchInterval: false,
      refetchOnWindowFocus: false,
      retry: false,
    })),
  });
  // 后端定时任务的推送读数：按 iid 合并，只覆盖本次真的下发的账号。
  const [pushedQuotas, setPushedQuotas] = useState<Record<string, ModelFreeQuota>>({});
  useEffect(() => {
    let disposed = false;
    let unbind: (() => void) | undefined;
    void listen<Record<string, ModelFreeQuota[]>>('quota:refreshed', ({ payload }) => {
      if (disposed || !payload || typeof payload !== 'object') return;
      setPushedQuotas((prev) => ({ ...prev, ...quotaPayloadToLiveMap(payload) }));
    }).then((off) => {
      // StrictMode 下 effect 可能先卸载后 resolve，避免解绑函数泄漏
      if (disposed) off();
      else unbind = off;
    });
    return () => {
      disposed = true;
      unbind?.();
    };
  }, []);
  const liveQuotas: Record<string, ModelFreeQuota> = {};
  const liveFetching = new Set<string>();
  liveTargets.forEach((t, i) => {
    const key = `${t.iid}|${t.model}`;
    const q = liveQueries[i];
    if (q?.data) liveQuotas[key] = q.data;
    if (q?.isFetching) liveFetching.add(key);
  });
  // 推送是后端定时任务刚取到的权威读数，盖掉首屏探测的旧值。
  Object.assign(liveQuotas, pushedQuotas);
  // 手动刷新：重新发起对应查询；只在用户主动点时提示「平台未提供」。
  const refreshQuota = (row: AccountView, model: string) => {
    const i = liveTargets.findIndex((t) => t.iid === row.iid && t.model === model);
    const q = liveQueries[i];
    if (!q) return;
    // 先撤掉这个键上的推送旧值，否则本次探测结果会被它盖住看不见。
    const key = `${row.iid}|${model}`;
    setPushedQuotas((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
    void q.refetch().then((r) => {
      if (r.isSuccess && r.data === null) toast(QUOTA_NO_SOURCE_TOAST);
      else if (r.isError) toast(errMsg(r.error));
    });
  };
  if (loading) {
    return (
      <div className="flex flex-col gap-2" aria-busy="true">
        {Array.from({ length: 4 }).map((_, i) => (
          <div key={i} className="flex items-center gap-4 rounded-xl bg-card px-4 py-4">
            <SkeletonBlock className="h-4 w-40" />
            <span className="flex-1" />
            <SkeletonBlock className="h-4 w-16" />
          </div>
        ))}
      </div>
    );
  }

  const cell = (key: string, row: AccountView) =>
    byKey.get(key)?.cell(row, props.queryErrors, props.featureOn);

  return (
    <div className="flex flex-col gap-5" aria-label="账号列表">
      {groups.map((group) => (
        <section key={group.key} data-group={group.key} className="min-w-0">
          <GroupHeader group={group} props={props} />

          <ul className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3" aria-label={`${group.label}账号`}>
            {group.rows.map((row) => {
              const state = rowState(row, props);
              const badge = groupBadge(row, props);
              const loginCell = cell('login', row);
              const creditCell = cell('credit', row);
              const expiringCell = cell('expiring', row);
              const checkinCell = cell('checkin', row);
              // 凭据形态取 row.login.shape，不取 loginCell.sub：
              // sub 会被健康装饰改写成「已停用 / 最近失败…」，那是状态不是凭据形态，
              // 混进「会话档案 · Token 剩 26 天」这一行会读成「这个号是已停用档案」。
              const shape = row.login?.shape.label;
              const token = row.login?.switchable ? tokenState(tokenExpiryOf(row.iid)) : null;
              const checkin = checkinText(checkinCell);
              // WorkBuddy 的签到由任务板统一管，卡片上不再摆参与开关
              const checkinEffective = props.effective?.[row.iid]?.checkin;
              const showCheckinSwitch =
                group.key !== 'workbuddy' &&
                row.requires_checkin &&
                props.featureOn(platformOf(row), 'checkin') &&
                !!checkinEffective;
              // 积分 / 余额排第一；没有文字的格子连整排一起省掉
              const hasFirstRow = !!(creditCell?.text || loginCell?.text || shape);
              const hasSecondRow = !!(
                token?.text ||
                checkin ||
                expiringCell?.text ||
                showCheckinSwitch
              );
              const hasMetric = group.key === 'zcode' || hasFirstRow || hasSecondRow;
              const actions = cardActions(row, props);
              return (
                <li
                  key={row.iid}
                  data-iid={row.iid}
                  data-platform={group.key}
                  className={cn(
                    'group relative flex flex-col gap-2.5 rounded-xl border border-line bg-bg p-3',
                    'shadow-card account-card transition-[box-shadow,opacity] duration-[var(--dur-1)]',
                    state.selectedRow && 'bg-accent-soft/60 ring-1 ring-accent/25',
                    props.switchingIid === row.iid && 'switch-pending',
                    props.switchedIid === row.iid && 'switch-flash',
                    state.isDragging && 'opacity-40',
                    state.dim && 'opacity-60',
                  )}
                  style={state.dropStyle}
                >
                  <div className="flex min-w-0 items-start gap-1.5">
                    <DragHandle row={row} props={props} />
                    <div className="min-w-0 flex-1">
                      <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
                        <CellText
                          cell={{ text: row.name }}
                          onOpen={() => props.onSelect(row.iid)}
                          openLabel={`打开「${row.name}」的账号详情`}
                        />
                        {badge?.text !== '当前登录' && <BadgeView badge={badge} />}
                        {!row.enabled && (
                          <span className="shrink-0 rounded-full bg-hover px-2 py-1 text-xs font-medium leading-none text-fg2 ring-1 ring-inset ring-line">
                            已停用
                          </span>
                        )}
                      </div>
                      {row.note && (
                        <span className="mt-1 block truncate text-xs text-muted" title={row.note}>
                          {row.note}
                        </span>
                      )}
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <CardActions actions={actions} />
                      <UidButton iid={row.iid} name={row.name} />
                    </div>
                  </div>

                  {/* 积分 / 余额排第一；有值的格子平分整行，空格与空排都不画。 */}
                  {hasMetric && (
                    <div className="flex flex-col gap-1.5 border-t border-line pt-2.5">
                      {group.key === 'zcode' ? (
                        /* 额度型平台：配额按模型逐条画进度条，是唯一必须占满整行的一块。 */
                        <div className="min-w-0 rounded-xl bg-card/70 px-3 py-2.5 ring-1 ring-line/70">
                          <div className="flex items-center justify-between text-xs text-muted">
                            <span className="truncate">{group.presentation.creditLabel}</span>
                            <span>按模型</span>
                          </div>
                          <div className="mt-2">
                            <QuotaBars quota={row.quota ?? {}} />
                          </div>
                        </div>
                      ) : (
                        hasFirstRow && (
                          <div className="flex gap-1.5">
                            <Metric
                              label={group.presentation.creditLabel}
                              value={creditCell?.text}
                              tone={creditCell?.tone}
                              emphasis
                            />
                            <Metric label="登录态" value={loginCell?.text} tone={loginCell?.tone} />
                            <Metric label="凭据形态" value={shape} />
                          </div>
                        )
                      )}
                      {hasSecondRow && (
                        <div className="flex gap-1.5">
                          <Metric label="Token" value={token?.text} tone={token?.tone} />
                          <Metric
                            label="签到"
                            value={checkin}
                            tone={checkinCell?.tone}
                            extra={
                              showCheckinSwitch ? (
                                <Switch
                                  size="sm"
                                  checked={checkinEffective?.enabled ?? false}
                                  disabled={!!props.busyKey}
                                  label={`「${row.name}」参与自动签到`}
                                  hint={
                                    '参与自动签到\n打开后每天定时任务只签打开了这项的账号；手动签到不受影响'
                                  }
                                  onCheckedChange={() => props.handlers.onToggleCheckin(row)}
                                />
                              ) : undefined
                            }
                          />
                          <Metric label="最近到期" value={expiringCell?.text} tone={expiringCell?.tone} />
                        </div>
                      )}
                      {row.platform === 'workbuddy' && (
                        <div className="flex flex-col gap-1.5">
                          {FREE_QUOTA_MODELS.map(({ label, probeModel }) => {
                            const now = Date.now();
                            const free = freeQuotaOf(row.iid).find((q) => q.label === label);
                            const isLive = !!liveQuotas[`${row.iid}|${probeModel}`];
                            const left = quotaLeft(free, now);
                            const text = quotaStatusText({ free, left, now });
                            const tone =
                              left === null ? 'ok' : left <= 10 ? 'bad' : left <= 30 ? 'warn' : 'ok';
                            const busy = liveFetching.has(`${row.iid}|${probeModel}`);
                            return (
                              <div
                                key={label}
                                className="min-w-0 rounded-xl bg-card/70 px-3 py-2.5 ring-1 ring-line/70"
                              >
                                <div className="flex items-center justify-between gap-2 text-xs leading-tight">
                                  <span className="truncate text-fg2">
                                    {label}
                                    {free && !isLive && (
                                      <span className="ml-1 text-muted">（本地参考）</span>
                                    )}
                                  </span>
                                  <span className="flex shrink-0 items-center gap-2 tabular-nums text-muted">
                                    {text}
                                    <button
                                      type="button"
                                      className="rounded p-0.5 text-muted hover:text-fg"
                                      aria-label={`刷新 ${label} 的实时额度`}
                                      title="发一次最小对话取服务端实时额度，会消耗极少量额度"
                                      disabled={!!busy || !!props.busyKey}
                                      onClick={() => refreshQuota(row, probeModel)}
                                    >
                                      {busy ? <IconLoading /> : <ICONS.refresh />}
                                    </button>
                                  </span>
                                </div>
                                {left !== null && (
                                  <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-line">
                                    <div
                                      className={cn(
                                        'quota-bar h-full rounded-full',
                                        `quota-bar-${tone}`,
                                      )}
                                      style={{ width: `${left}%` }}
                                    />
                                  </div>
                                )}
                              </div>
                            );
                          })}
                        </div>
                      )}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      ))}
    </div>
  );
}
