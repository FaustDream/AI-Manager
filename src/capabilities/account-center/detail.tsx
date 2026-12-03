// 账号详情弹窗：一个账号一块屏幕，按标签页拆成概览 / 积分批次 / 领取记录 / 猫猫旅行。
//
// **只读**：这里只回答问题（这个号是谁、余额多少、批次什么时候到期、领过什么），
// 不做任何写操作。切换、签到、刷新、授权、改名、备注全部在账号卡片上——
// 用户在列表就能把事做完，不必先点开一个弹窗再找按钮。
//
// 数据全部来自本地库（点开一行才查），不打平台接口；弹窗开着时定时重读一次，
// 后台签到/旅行写入即使漏了事件，领取记录也会很快自己出现。
import { useQuery } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import type { ReactNode } from 'react';
import { queryCmd } from '@/lib/cmd';
import { daysUntil, fmtAmount, fmtDay, fmtTime } from '@/lib/format';
import { cn } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { Hint, Notice, Tabs, Tag } from '@/components/ui';
import type {
  AccountDetail,
  AccountView,
  CodebuddyTargetStatus,
  CreditClaim,
  CreditLot,
  RewardCredits,
  RewardPackage,
} from '@/lib/types';
import {
  FEATURE_CHECKIN,
  FEATURE_SWITCH_IDE,
  FEATURE_SWITCH_IDEA,
  FEATURE_TRAVEL,
  featurePlatform,
  usePlatformFeatures,
} from '@/lib/features';
import { TravelCard } from './travel';
import { creditUnit } from './credit-unit';
import { FAIL_LABEL, TRANSIENT_FAIL } from './columns';
import { DataTable, type Column } from '@/components/ui/table';

const claimSources: Record<string, string> = { checkin: '签到', activity: '活动', travel: '猫猫旅行' };
const claimColumns = (unit: string): Column<CreditClaim>[] => [
  {
    key: 'date',
    header: '日期',
    width: 160,
    truncate: true,
    sortValue: (row) => row.claimed_at,
    cell: (row) => fmtTime(row.claimed_at),
  },
  {
    key: 'source',
    header: '来源',
    width: 100,
    truncate: true,
    sortValue: (row) => claimSources[row.source] ?? row.source,
    cell: (row) => claimSources[row.source] ?? row.source,
  },
  {
    key: 'amount',
    header: unit,
    width: 100,
    align: 'right',
    sortValue: (row) => row.amount,
    cell: (row) => (row.amount == null ? '未提供' : fmtAmount(row.amount)),
  },
  {
    key: 'description',
    header: '描述',
    truncate: true,
    sortValue: (row) => row.description,
    cell: (row) => row.description,
  },
];

/** 批次行加一层稳定 key：lot_key/label 可能重复，拼上原顺序保证唯一。 */
type LotRow = { lot: CreditLot; key: string };

const lotColumns: Column<LotRow>[] = [
  {
    key: 'expires',
    header: '到期',
    width: 112,
    className: 'tabular-nums',
    cell: (row) => fmtDay(row.lot.expires_at),
  },
  {
    key: 'amount',
    header: '金额',
    width: 112,
    className: 'tabular-nums',
    cell: (row) => fmtAmount(row.lot.amount),
  },
  {
    key: 'label',
    header: '类型 / 发放',
    truncate: true,
    cell: (row) => (
      <span>
        {row.lot.label || (row.lot.lot_key ? '签到发放' : '平台批次')}
        {row.lot.granted_at && (
          <span className="ml-2 text-xs text-muted">{fmtDay(row.lot.granted_at)} 发放</span>
        )}
      </span>
    ),
  },
  {
    key: 'status',
    header: '状态',
    width: 128,
    align: 'right',
    cell: (row) => {
      const days = daysUntil(row.lot.expires_at);
      const tone = days === null ? 'muted' : days < 0 ? 'bad' : days <= 7 ? 'warn' : 'muted';
      const text =
        days === null
          ? '长期'
          : days < 0
            ? '已过期'
            : days === 0
              ? '今天到期'
              : `剩 ${days} 天`;
      return <Tag tone={tone}>{text}</Tag>;
    },
  },
];

const rewardColumns: Column<RewardPackage>[] = [
  {
    key: 'name',
    header: '来源包',
    truncate: true,
    className: 'max-w-[200px]',
    cell: (pkg) => pkg.name,
  },
  {
    key: 'remain',
    header: '剩余 / 总量',
    align: 'right',
    cell: (pkg) => `${fmtAmount(pkg.remain)} / ${fmtAmount(pkg.size)}`,
  },
  {
    key: 'count',
    header: '批次',
    align: 'right',
    cell: (pkg) => pkg.count,
  },
  {
    key: 'expires',
    header: '最晚到期',
    align: 'right',
    cell: (pkg) => (pkg.expires_at ? fmtDay(pkg.expires_at) : '—'),
  },
];

/** 剩余额度的告警档：≤10% 红、≤30% 黄、其余不告警。指标卡与额度条共用这一组阈值。 */
type QuotaTone = 'bad' | 'warn' | null;

function leftTone(left: number | null): QuotaTone {
  if (left === null) return null;
  return left <= 10 ? 'bad' : left <= 30 ? 'warn' : null;
}

/**
 * 额度利用率条：首次从 0 长到目标（延迟 80ms 让文字先落位），之后 used 变化直接过渡。
 * 刷新额度是低频动作，硬切的话用户看不出「这一条到底动没动」。
 * role=progressbar 让读屏能报出已用百分比，而不是只看到一行小字。
 */
function QuotaBar({ used, tone }: { used: number; tone: QuotaTone }) {
  const target = Math.min(100, used);
  const [pct, setPct] = useState(0);
  const mounted = useRef(false);
  useEffect(() => {
    if (mounted.current) {
      setPct(target);
      return;
    }
    mounted.current = true;
    const timer = window.setTimeout(() => setPct(target), 80);
    return () => window.clearTimeout(timer);
  }, [target]);
  return (
    <div
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(target)}
      aria-label="额度已用比例"
      className="h-1.5 overflow-hidden rounded-full bg-hover"
    >
      <div
        className={cn(
          'h-full rounded-full transition-[width,background-color] duration-[var(--dur-4)] ease-[var(--ease-std)]',
          // 有余量时用强调色：这条度量的是用量，不是告警
          tone === 'bad' ? 'bg-bad' : tone === 'warn' ? 'bg-warn' : 'bg-accent',
        )}
        style={{ width: `${pct}%` }}
      />
    </div>
  );
}

function Stat({
  label,
  value,
  tone,
  strong,
}: {
  label: string;
  value: string;
  tone?: 'ok' | 'warn' | 'bad';
  strong?: boolean;
}) {
  return (
    <div className="min-w-0 rounded-xl bg-bg/70 px-4 py-3 ring-1 ring-line/70">
      <div className="text-xs text-muted">{label}</div>
      <Hint
        content={value}
        focusable={false}
        className={cn(
          'mt-0.5 block truncate tabular-nums',
          strong ? 'text-xl font-semibold' : 'text-lg font-semibold',
          tone === 'ok' && 'text-ok',
          tone === 'warn' && 'text-warn',
          tone === 'bad' && 'text-bad',
        )}
      >
        {value}
      </Hint>
    </div>
  );
}

function CardTitle({ children, right }: { children: ReactNode; right?: ReactNode }) {
  return (
    <div className="flex flex-1 flex-wrap items-baseline gap-2">
      <h3 className="text-md font-semibold tracking-tight text-fg">{children}</h3>
      <span className="flex-1" />
      {right && <span className="text-xs text-muted">{right}</span>}
    </div>
  );
}

type DetailTab = 'overview' | 'lots' | 'claims' | 'travel';

function DetailTabs({
  tab,
  items,
  onChange,
}: {
  tab: DetailTab;
  items: { key: DetailTab; label: string }[];
  onChange: (tab: DetailTab) => void;
}) {
  return (
    <Tabs
      label="账号详情分区"
      size="md"
      variant="solid"
      value={tab}
      className="self-start"
      onValueChange={(next) => onChange(next as DetailTab)}
      items={items.map((item) => ({ value: item.key, label: item.label }))}
    />
  );
}

export function AccountDetailDialog({
  account,
  isCurrent,
  error,
  onClose,
}: {
  account: AccountView;
  isCurrent: boolean;
  error?: string;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<DetailTab>('overview');
  // 哪个软件显示哪个入口由「设置 → 各软件功能」决定，这里不再写死平台名
  const features = usePlatformFeatures();

  // CodeBuddy 两个客户端的登录状态：只读展示（切换在卡片上）。
  // 两个入口都关掉就连状态都不查——状态卡不渲染。
  const ideSwitchOn = features.on(featurePlatform(account.platform, account.iid), FEATURE_SWITCH_IDE);
  const ideaSwitchOn = features.on(
    featurePlatform(account.platform, account.iid),
    FEATURE_SWITCH_IDEA,
  );
  const canSwitchCodebuddy = ideSwitchOn || ideaSwitchOn;

  const detail = useQuery<AccountDetail>({
    queryKey: ['detail', account.iid],
    queryFn: () => queryCmd('checkin_detail', { iid: account.iid }),
    // 详情只读本地库，代价很低；弹窗开着就定时重读一次，
    // 后台签到/旅行写入即使漏了事件，领取记录也会很快自己出现。
    refetchInterval: 15_000,
  });

  // CodeBuddy IDE / CodeBuddy 插件现在登的是谁——只展示，不在这里切。
  const codebuddyTargets = useQuery<CodebuddyTargetStatus[]>({
    queryKey: ['codebuddy-targets'],
    queryFn: () => queryCmd('account_codebuddy_targets'),
    enabled: canSwitchCodebuddy,
  });

  // 平台奖励积分明细：按包名聚合的完整口径。属于「看」而不是「操作」，
  // 所以放在批次页里直接展示，不再让用户先点一个按钮才看得到。
  const reward = useQuery<RewardCredits>({
    queryKey: ['reward-credits', account.iid],
    queryFn: () => queryCmd('account_reward_credits', { iid: account.iid }),
    enabled: tab === 'lots' && account.platform === 'workbuddy',
    retry: false,
  });

  // Token 自身的 exp：只对「有完整凭据 + 平台可写回」的账号读取。
  // 它和「凭据到期」分开显示：后者优先取客户端票据写的时间，这里只认 token 的 exp。
  const tokenExpiry = useQuery<number | null>({
    queryKey: ['token-expiry', account.iid],
    queryFn: () => queryCmd('account_token_expiry', { iid: account.iid }),
    enabled: account.login?.switchable === true,
    retry: false,
    staleTime: 30_000,
  });

  const d = detail.data;
  const now = Date.now();
  // 豆包只做只读积分查询：平台回的是累计额度，没有批次也没有到期日
  const isDoubao = account.platform === 'doubao';

  // 批次：按到期日从近到远；没有到期日的排最后
  const lots = [...(d?.lots ?? [])].sort((a, b) =>
    (a.expires_at ?? '9999').localeCompare(b.expires_at ?? '9999'),
  );
  const nearest = lots.find((lot) => lot.expires_at && new Date(lot.expires_at).getTime() > now);
  const nearestDays = daysUntil(nearest?.expires_at);
  // 「10 天内到期」取列表同一份结论（后端算好的三态）：详情自己重算会与列表对不上，
  // 也分不清「平台说没有剩余批次」和「还没拿到过批次」。
  const expiring = account.expiring_10d ?? null;
  const quota = Object.entries(d?.quota ?? account.quota).sort((a, b) => b[1] - a[1]);
  // 只有额度型平台（ZCode）的「更新时间」说的是配额；其余平台别拿批次缓存时刻冒充
  const quotaAt = account.platform === 'zcode' ? (d?.quota_at ?? account.quota_at) : null;
  const lastError = error ?? account.error;
  // 「最近查询」不能只看本次会话：上周失败的号也该说失败，否则和登录态列的「登录可能失效」自相矛盾
  const lastFailLabel = account.last_fail_kind
    ? (FAIL_LABEL[account.last_fail_kind] ?? account.last_fail_kind)
    : null;
  const transientFail = account.last_fail_kind
    ? TRANSIENT_FAIL.has(account.last_fail_kind)
    : false;
  const failTitle =
    lastError ??
    (lastFailLabel
      ? `上次查询失败：${lastFailLabel}${
          account.last_fail_at ? `（${fmtTime(account.last_fail_at)}）` : ''
        }`
      : undefined);
  const failText = lastError
    ? '失败'
    : lastFailLabel
      ? transientFail
        ? lastFailLabel
        : '失败'
      : '正常';
  const credDays = daysUntil(account.expires_at);
  const tokenDays = daysUntil(tokenExpiry.data ?? null);
  // 额度型账号没有积分余额：主指标直接给最紧窗口的剩余百分比，别只显示「—」
  const tightest = quota.length > 0 ? Math.max(...quota.map(([, used]) => used)) : null;
  const quotaLeft = tightest === null ? null : Math.max(0, 100 - tightest);

  // 这个账号实际所属的平台（WorkBuddy 国际版走 workbuddy_intl），开关按它取
  const platformKey = featurePlatform(account.platform, account.iid);
  const checkinOn = features.on(platformKey, FEATURE_CHECKIN);
  const travelOn = features.on(platformKey, FEATURE_TRAVEL);
  const showTravel = travelOn && account.has_secret;

  const claims = d?.claims ?? [];
  const unit = creditUnit(account.platform);
  const tabs: { key: DetailTab; label: string }[] = [
    { key: 'overview', label: '概览' },
    { key: 'lots', label: `${unit}批次（${lots.length}）` },
    { key: 'claims', label: `领取记录（${claims.length}）` },
    ...(showTravel ? [{ key: 'travel' as const, label: '猫猫旅行' }] : []),
  ];

  return (
    <Dialog
      open
      xwide
      title={account.name}
      subtitle={
        <span className="flex flex-wrap items-center gap-1.5">
          {isCurrent && <Tag tone="ok">当前登录</Tag>}
          {!account.has_secret && <Tag tone="warn">无凭据</Tag>}
        </span>
      }
      onClose={onClose}
    >
      <div className="flex flex-col gap-4">
        <DetailTabs tab={tab} items={tabs} onChange={setTab} />

        {tab === 'overview' && (
          <div className="flex flex-col gap-4">
            {/* 结论层：最快的到期放第一格（≤7 天变警示色），余额第二，10 天内到期合计第三 */}
            <div className="grid grid-cols-1 gap-px overflow-hidden rounded-lg border border-line bg-line sm:grid-cols-3">
              {nearest?.expires_at && checkinOn ? (
                <Stat
                  label="最近到期"
                  value={`${fmtDay(nearest.expires_at)} · ${
                    nearestDays !== null && nearestDays >= 0
                      ? `剩 ${nearestDays} 天`
                      : fmtAmount(nearest.amount)
                  }`}
                  tone={nearestDays !== null && nearestDays <= 7 ? 'warn' : undefined}
                  strong
                />
              ) : (
                /* 没有到期批次、或这个平台没有签到体系：换成本地确实有的凭据到期，
                   不再占一格的「—」，让这一屏只显示对当前账号有意义的信息。 */
                <Stat
                  label="凭据到期"
                  value={
                    account.expires_at
                      ? `${fmtDay(account.expires_at)}${
                          credDays === null
                            ? ''
                            : credDays < 0
                              ? ` · 已过期 ${Math.abs(credDays)} 天`
                              : ` · 剩 ${credDays} 天`
                        }`
                      : '平台未提供'
                  }
                  tone={credDays !== null && credDays <= 3 ? 'warn' : undefined}
                  strong
                />
              )}
              <Stat
                label={
                  quota.length > 0
                    ? '积分 / 配额'
                    : isDoubao
                      ? '累计体验额度'
                      : `${unit}余额`
                }
                value={
                  quotaLeft !== null && (d?.balance ?? account.balance) === null
                    ? `剩 ${Math.round(quotaLeft)}%`
                    : fmtAmount(d?.balance ?? account.balance)
                }
                tone={leftTone(quotaLeft) ?? undefined}
              />
              <Stat
                label="10 天内到期"
                value={expiring === null ? '—' : expiring > 0 ? fmtAmount(expiring) : '无'}
                tone={expiring !== null && expiring > 0 ? 'warn' : undefined}
              />
            </div>

            {/* 账号信息：这是谁、凭据能不能用。UID 与复制在卡片上，这里不重复。 */}
            <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
              <div className="border-b border-line px-4 py-2.5">
                <CardTitle>账号信息</CardTitle>
              </div>
              <dl className="grid grid-cols-[max-content_minmax(0,1fr)_max-content_minmax(0,1fr)] gap-x-6 gap-y-2 px-4 py-3 text-sm">
                <dt className="text-muted">平台</dt>
                <dd className="truncate">{account.platform_label}</dd>
                <dt className="text-muted">凭据</dt>
                <dd className="truncate">
                  {account.has_secret
                    ? `已保存${account.source ? `（${account.source}）` : ''}`
                    : '未保存'}
                </dd>
                <dt className="text-muted">凭据到期</dt>
                <dd
                  className={cn(
                    'truncate',
                    credDays !== null && credDays < 0 && 'text-bad',
                    credDays !== null && credDays >= 0 && credDays <= 3 && 'text-warn',
                  )}
                >
                  {account.expires_at
                    ? `${fmtDay(account.expires_at)}${
                        credDays === null
                          ? ''
                          : credDays < 0
                            ? ` · 已过期 ${Math.abs(credDays)} 天`
                            : ` · 剩 ${credDays} 天`
                      }`
                    : '平台未提供'}
                </dd>
                {account.login?.switchable && (
                  <>
                    <dt className="text-muted">Token 有效期</dt>
                    <dd
                      className={cn(
                        'truncate',
                        tokenDays !== null && tokenDays < 0 && 'text-bad',
                        tokenDays !== null && tokenDays >= 0 && tokenDays <= 3 && 'text-warn',
                      )}
                    >
                      {tokenExpiry.data
                        ? `${fmtDay(tokenExpiry.data)}${
                            tokenDays === null
                              ? ''
                              : tokenDays < 0
                                ? ` · 已过期 ${Math.abs(tokenDays)} 天`
                                : ` · 剩 ${tokenDays} 天`
                          }`
                        : tokenExpiry.isLoading
                          ? '读取中…'
                          : '平台未提供'}
                    </dd>
                  </>
                )}
                {quotaAt && (
                  <>
                    <dt className="text-muted">配额更新</dt>
                    <dd>{fmtTime(quotaAt)}</dd>
                  </>
                )}
                <dt className="text-muted">最近查询</dt>
                <dd
                  className={cn(
                    'truncate',
                    lastError || (lastFailLabel && !transientFail) ? 'text-bad' : '',
                    !lastError && lastFailLabel && transientFail && 'text-warn',
                  )}
                >
                  <Hint content={failTitle ?? '没有记录到查询失败'} focusable={false}>
                    {failText}
                  </Hint>
                </dd>
              </dl>
              {account.note && (
                <p className="border-t border-line px-4 py-2 text-xs whitespace-pre-wrap text-muted">
                  <span className="text-fg2">备注：</span>
                  {account.note}
                </p>
              )}
            </section>

            {/* 额度窗口：只有额度型平台有 */}
            {quota.length > 0 && (
              <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
                <div className="border-b border-line px-4 py-2.5">
                  <CardTitle right={quotaAt ? `更新于 ${fmtTime(quotaAt)}` : undefined}>
                    额度窗口
                  </CardTitle>
                </div>
                <div className="grid gap-x-8 gap-y-3 px-4 py-3 md:grid-cols-2">
                  {quota.map(([name, used]) => {
                    const left = Math.max(0, 100 - used);
                    const tone = leftTone(left);
                    return (
                      <div key={name} className="min-w-0">
                        <div className="mb-1 flex items-baseline gap-2 text-xs">
                          <span className="truncate text-fg2">{name}</span>
                          <span className="flex-1" />
                          <span
                            className={cn(
                              'tabular-nums',
                              tone === 'bad'
                                ? 'text-bad'
                                : tone === 'warn'
                                  ? 'text-warn'
                                  : 'text-muted',
                            )}
                          >
                            已用 {used.toFixed(0)}% · 剩 {left.toFixed(0)}%
                          </span>
                        </div>
                        <QuotaBar used={used} tone={tone} />
                      </div>
                    );
                  })}
                </div>
              </section>
            )}
            {quota.length === 0 && account.platform === 'zcode' && (
              <p className="rounded-lg border border-line bg-card px-4 py-3 text-xs text-muted shadow-card">
                这个账号没有额度明细（Free 套餐或接口未下发）。
                {quotaAt
                  ? `上次刷新 ${fmtTime(quotaAt)}。`
                  : '在卡片上点「刷新积分」拉一次。'}
              </p>
            )}

            {/* CodeBuddy 系登录状态：只展示当前登的是谁；切换在卡片上 */}
            {canSwitchCodebuddy && (
              <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
                <div className="border-b border-line px-4 py-2.5">
                  <CardTitle>CodeBuddy 系登录</CardTitle>
                </div>
                <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-2.5 text-xs text-muted">
                  {codebuddyTargets.isLoading && <span>读取中…</span>}
                  {(codebuddyTargets.data ?? []).map((t) => (
                    <span key={t.key}>
                      {t.label}：
                      {!t.installed ? (
                        <span className="text-muted">未安装</span>
                      ) : t.current_name ? (
                        <span className="font-medium text-fg">
                          {t.current_name}
                          {t.edition === 'intl'
                            ? '（国际版）'
                            : t.edition === 'cn'
                              ? '（国内版）'
                              : ''}
                        </span>
                      ) : (
                        <span className="text-muted">未登录</span>
                      )}
                    </span>
                  ))}
                </div>
              </section>
            )}

            {lastError && <Notice tone="bad">最近一次查询失败：{lastError}</Notice>}
          </div>
        )}

        {tab === 'lots' && (
          <div className="flex flex-col gap-4">
            <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
              <div className="border-b border-line px-4 py-2.5">
                <CardTitle right={lots.length > 0 ? `共 ${lots.length} 笔` : undefined}>
                  积分批次
                </CardTitle>
              </div>
              {lots.length === 0 ? (
                <p className="px-4 py-8 text-sm text-muted">
                  {isDoubao
                    ? '豆包不提供批次明细与到期日：接口只回累计额度。官方规则是「赠送额度自发放起 30 天内有效」，这里不推算具体日期。'
                    : '平台没有返回剩余批次：积分可能已用完或已过期。本工具只展示平台给的批次，不拿本地发放记录顶替。'}
                </p>
              ) : (
                <div className="max-h-[52vh] overflow-auto">
                  <DataTable
                    columns={lotColumns}
                    rows={lots.map((lot, index) => ({
                      lot,
                      key: `${lot.lot_key || lot.label}-${index}`,
                    }))}
                    rowKey={(row) => row.key}
                    dense
                    stickyHead
                    className="text-sm"
                  />
                </div>
              )}
            </section>

            {/* 平台奖励积分：按包名聚合的完整口径，只读展示 */}
            {account.platform === 'workbuddy' && (
              <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
                <div className="border-b border-line px-4 py-2.5">
                  <CardTitle
                    right={
                      reward.data
                        ? `还有余额的 ${reward.data.packages.length} 个来源包`
                        : undefined
                    }
                  >
                    平台奖励积分
                  </CardTitle>
                </div>
                {reward.isLoading && <p className="px-4 py-3 text-xs text-muted">正在读取平台明细…</p>}
                {reward.isError && (
                  <p className="px-4 py-3 text-xs text-bad">
                    读取失败：{String(reward.error)}
                  </p>
                )}
                {reward.data && (
                  <div className="flex flex-col gap-2 px-4 py-3">
                    <div className="flex items-baseline gap-2">
                      <span className="text-xs text-muted">平台口径总积分</span>
                      <span className="text-lg font-semibold tabular-nums">
                        {fmtAmount(reward.data.total)}
                      </span>
                    </div>
                    {reward.data.packages.length === 0 ? (
                      <p className="text-xs text-muted">平台没有返回还有余额的资源包。</p>
                    ) : (
                      <DataTable
                        columns={rewardColumns}
                        rows={reward.data.packages}
                        rowKey={(pkg) => pkg.name}
                        dense
                        className="text-xs"
                      />
                    )}
                  </div>
                )}
              </section>
            )}
          </div>
        )}

        {tab === 'claims' && (
          <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
            <div className="border-b border-line px-4 py-2.5">
              <CardTitle right="最近 100 条 · 签到 / 活动 / 猫猫旅行">领取记录</CardTitle>
            </div>
            <div className="max-h-[56vh] overflow-auto">
              <DataTable
                columns={claimColumns(unit)}
                rows={claims}
                rowKey={(row) => row.event_key}
                loading={detail.isLoading}
                dense
                stickyHead
                // 默认最新在上：点表头可切「最早在上」，或按积分/来源排
                defaultSort={{ key: 'date', dir: 'desc' }}
                empty={
                  <p className="py-6 text-sm text-muted">
                    暂无领取记录；余额快照、旧批次和已领取状态不会补记。
                  </p>
                }
              />
            </div>
          </section>
        )}

        {tab === 'travel' && showTravel && (
          <section className="overflow-hidden rounded-lg border border-line bg-card shadow-card">
            <TravelCard account={account} />
          </section>
        )}
      </div>
    </Dialog>
  );
}
