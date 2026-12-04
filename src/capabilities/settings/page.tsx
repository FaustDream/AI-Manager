// 设置中心：通用（主题/桌面通知）、维护（本地服务/空间/回收站）与关于。
// 日志页收在这里做二级标签；capabilities/logs 只提供内容，不再占一级导航。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useEffect, useMemo, useState } from 'react';
import { Info, SlidersHorizontal, Wrench, type LucideIcon } from 'lucide-react';
import { capabilities } from '@/app/router';
import { usePageToggles } from '@/lib/ui-state';

import { navigate } from '@/lib/nav';
import { fmtSize } from '@/lib/format';
import { numOr } from '@/lib/num';
import { Button } from '@/components/ui/button';
import { Section } from '@/components/ui/card';
import { Dialog } from '@/components/ui/dialog';
import { Input, SkeletonBlock, StateBlock } from '@/components/ui/form';
import { Hint, Switch, Tabs, Tag, Tooltip } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import {
  disableNotify,
  enableNotify,
  notifyEnabled,
  notifyPermission,
  notifySupported,
  notifyTest,
  requestNotifyPermission,
  type NotifyPermission,
} from '@/lib/notify';
import { AboutPane } from './about';
import { AppearancePane } from './appearance';

import type {
  AppConfig,
  CapabilityMatrix,
  HealthReport,
  SelfcheckReport,
  SpaceEntry,
  SpaceReport,
} from '@/lib/types';

// 设置页只留三块：常规（外观 / 页面入口 / 通知）、维护（空间 / 回收站）、
// 关于（自检 / 已知限制 / 版本）。定时任务在账号配置页，日志收在本页二级标签。
type TabKey = 'general' | 'maintenance' | 'about';

export default function SettingsPage() {
  const [tab, setTab] = useState<TabKey>('general');
  return (
    <div className="stagger flex flex-col gap-5">
      <TabBar tab={tab} onChange={setTab} />
      {tab === 'general' && (
        <>
          <AppearancePane />
          <PageSwitchPane />
          <GeneralPane />
          <ConfigPane />
        </>
      )}
      {tab === 'maintenance' && (
        <>
          <Section title="本地服务" note="常驻进程不占一级导航格子">
            <Button variant="soft" size="sm" onClick={() => navigate('model-api')}>
              打开接口反代
            </Button>
          </Section>
          <RuntimePane />
          <MaintenancePane />
        </>
      )}
      {tab === 'about' && (
        <>
          {/* 顺序固定为 网络自检 → 已知限制 → 关于与更新：先排障，再看约束，最后才是版本 */}
          <SelfcheckPane />
          <LimitsPane />
          <AboutPane />
        </>
      )}
    </div>
  );
}

function TabBar({ tab, onChange }: { tab: TabKey; onChange: (t: TabKey) => void }) {
  const tabs: { key: TabKey; label: string; icon: LucideIcon }[] = [
    { key: 'general', label: '常规', icon: SlidersHorizontal },
    { key: 'maintenance', label: '维护', icon: Wrench },
    { key: 'about', label: '关于', icon: Info },
  ];
  return (
    <Tabs
      label="设置分区"
      size="md"
      variant="solid"
      value={tab}
      onValueChange={(next) => onChange(next as TabKey)}
      className="self-start"
      items={tabs.map((item) => {
        const Icon = item.icon;
        return { value: item.key, label: item.label, icon: <Icon size={14} /> };
      })}
    />
  );
}

function GeneralPane() {
  const [notifyOn, setNotifyOn] = useState(false);
  const [perm, setPerm] = useState<NotifyPermission>('unsupported');
  const [version, setVersion] = useState('');

  // 权限可能被用户在浏览器站点设置里改（页面本身收不到事件），
  // 所以每次窗口重新获得焦点都按真实权限校正一次开关显示。
  useEffect(() => {
    queryCmd('app_version').then(setVersion).catch(() => {});
    const sync = () => {
      setNotifyOn(notifyEnabled());
      setPerm(notifyPermission());
    };
    sync();
    window.addEventListener('focus', sync);
    document.addEventListener('visibilitychange', sync);
    return () => {
      window.removeEventListener('focus', sync);
      document.removeEventListener('visibilitychange', sync);
    };
  }, []);

  return (
    <Section
      title="通用"
      actions={version && <span className="text-xs text-muted">当前版本 v{version}</span>}
    >
      <div className="flex flex-col gap-4">
        <div>
          <label className="flex items-center gap-3 text-sm">
            <Switch
              // 开关状态以「浏览器权限 + 本地开关」双满足为准：
              // 权限没给时哪怕本地开着也发不出去，不能让开关骗人。
              checked={notifyOn && perm === 'granted'}
              disabled={!notifySupported()}
              label="桌面通知"
              onCheckedChange={async (next) => {
                if (!next) {
                  disableNotify();
                  setNotifyOn(false);
                  setPerm(notifyPermission());
                  toast('已关闭桌面通知');
                  return;
                }
                const permission = await requestNotifyPermission();
                setPerm(permission);
                if (permission === 'granted') {
                  const ok = await enableNotify();
                  setNotifyOn(ok);
                  toast('已开启桌面通知：标签页在后台时会提醒签到与活动轮询、登录结果、领取入账与凭据临期');
                } else if (permission === 'denied') {
                  setNotifyOn(false);
                  toast(
                    '浏览器拒绝了通知权限。点地址栏左侧的站点设置 → 通知 → 允许，再回来打开这个开关',
                  );
                } else if (permission === 'unsupported') {
                  setNotifyOn(false);
                  toast('当前页面不是安全上下文或不支持系统通知，无法开启');
                } else {
                  setNotifyOn(false);
                  toast('授权没有完成（可能关掉了授权框），再点一次开关即可重新申请');
                }
              }}
            />
            <span className="font-medium">桌面通知</span>
          </label>
          <p className="mt-1.5 pl-[26px] text-xs text-muted">
            {perm === 'unsupported'
              ? '此浏览器不支持系统通知'
              : perm === 'granted'
                ? '浏览器权限已允许 · 签到与活动轮询、登录结果、领取入账、凭据临期会弹系统通知（标签页在后台时）'
                : perm === 'denied'
                  ? '浏览器已拒绝通知权限：点地址栏左侧的站点设置 → 通知 → 允许，再回来打开开关'
                  : '还没授权：打开开关时浏览器会弹出授权框，点「允许」即可'}
          </p>
          {perm === 'granted' && (
            <p className="mt-1 pl-[26px] text-xs">
              <button
                type="button"
                className="cursor-pointer text-accent underline-offset-2 hover:underline"
                onClick={() => {
                  const sent = notifyTest();
                  if (!notifyOn) {
                    toast('先打开上面的开关，再来试发（权限已允许，开关还没开）');
                    return;
                  }
                  toast(
                    sent
                      ? '已发出测试通知：没看到请检查 Windows 通知中心是否把浏览器静音了'
                      : '测试通知没有发出去：确认系统通知没被关闭',
                  );
                }}
              >
                发一条测试通知
              </button>
            </p>
          )}
        </div>

      </div>
    </Section>
  );
}

/**
 * 「功能开关」：一级页面在这里统一开关，清单来自能力注册表——新加的同级页面
 * 自动出现在这里，不用再改一份名单。只影响导航入口与跨页跳转，不删数据、
 * 不卸载能力；`alwaysOn`（设置页）不提供关闭项。
 */
function PageSwitchPane() {
  const [hidden, setEnabled] = usePageToggles();
  const pages = useMemo(
    () => capabilities().filter((cap) => !cap.manifest.hidden && !cap.manifest.alwaysOn),
    [],
  );

  return (
    <Section title="功能开关">
      <div className="grid gap-x-8 gap-y-2 md:grid-cols-2">
        {pages.map((cap) => (
          <label
            key={cap.manifest.id}
            className="flex min-w-0 cursor-pointer items-center gap-3 text-sm"
          >
            <Switch
              checked={!hidden.has(cap.manifest.id)}
              onCheckedChange={(next) => setEnabled(cap.manifest.id, next)}
              label={cap.manifest.title}
            />
            <span className="truncate font-medium">{cap.manifest.title}</span>
            <span className="shrink-0 text-xs text-muted">{cap.manifest.note}</span>
          </label>
        ))}
      </div>
    </Section>
  );
}

/**
 * 「配置」区：应用运行参数的唯一调整入口（data/config.toml 的界面通道）。
 * 保存 = config_set：立即生效并写回文件；手改文件则重启生效。
 * 内容分级：数字输入 = 精调项，开关 = 显式授权项，保存按钮 = 唯一主操作。
 */
function ConfigPane() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const [draft, setDraft] = useState<AppConfig | null>(null);

  useEffect(() => {
    queryCmd('config_get')
      .then(setDraft)
      .catch(() => {});
  }, []);

  if (!draft) return null;

  const patch = (change: Partial<AppConfig>) => setDraft({ ...draft, ...change });

  return (
    <Section title="资料库配置" note="data\config.toml · 账号相关参数已移到「账号配置」">
      {/* 资料库采集的阈值都走这一份配置：改完保存即生效，不另写轮询。 */}
      <div className="mt-3 border-t border-line pt-3">
        <div className="mb-1 flex items-center gap-2 text-xs font-semibold text-fg2">
          资料库采集
          <span className="font-normal text-muted">数值越界会在保存时按允许范围修正</span>
        </div>
        <div className="grid gap-3 md:grid-cols-2">
          <label className="flex items-center gap-3 text-sm">
            <Switch
              checked={draft.catalog.enabled}
              onCheckedChange={(checked) => patch({ catalog: { ...draft.catalog, enabled: checked } })}
              label="自动采集"
            />
          </label>
          {([
            ['同步间隔', 'sync_interval_min', '分钟'],
            ['热刷新间隔', 'hot_interval_min', '分钟'],
            ['热刷新页预算', 'hot_max_pages', '页'],
            ['全量检查', 'full_check_days', '天'],
            ['历史天数', 'history_days', '天'],
            ['未来天数', 'future_days', '天'],
            ['每轮分页预算', 'max_pages_per_job', '页'],
            ['请求间隔', 'request_gap_ms', '毫秒'],
            ['单源超时', 'source_timeout_secs', '秒'],
            ['详情刷新', 'detail_interval_hours', '小时'],
            ['重试次数', 'retry_count', '次'],
            ['重试间隔', 'retry_delay_ms', '毫秒'],
          ] as const).map(([label, key, unit]) => (
            <label key={key} className="flex items-center gap-3 text-sm">
              <span className="w-28 shrink-0 text-muted">{label}</span>
              <Input
                type="number"
                min={1}
                className="w-24"
                value={draft.catalog[key]}
                onChange={(event) =>
                  patch({ catalog: { ...draft.catalog, [key]: numOr(event.target.value, draft.catalog[key]) } })
                }
              />
              <span className="text-xs text-muted">{unit}</span>
            </label>
          ))}
        </div>
        <label className="mt-2 flex items-center gap-3 text-sm">
          <span className="w-28 shrink-0 text-muted">关注国家</span>
          <Input
            className="min-w-0 flex-1"
            value={draft.catalog.countries.join(', ')}
            onChange={(event) =>
              patch({
                catalog: {
                  ...draft.catalog,
                  countries: event.target.value
                    .split(/[,，\s]+/)
                    .map((code) => code.trim().toUpperCase())
                    .filter(Boolean),
                },
              })
            }
          />
        </label>
      </div>

      {/* 参数口径集中成可见说明，不再藏在悬停气泡里。 */}
      <details className="mt-4 rounded-xl border border-line bg-bg/50 px-4 py-2.5 text-xs text-muted">
        <summary className="cursor-pointer font-medium text-fg2">参数说明</summary>
        <dl className="mt-3 grid gap-x-8 gap-y-2 md:grid-cols-2">
          {[
            ['自动采集', '关闭后不再自动采集；手动采集与已有资料不受影响。'],
            ['同步间隔', '两轮自动采集之间等多久；调大更省请求，调小更新更勤。'],
            ['热刷新间隔', '最新更新热刷新多久跑一轮；0 = 关闭热刷新。'],
            ['热刷新页预算', '热刷新单源页数；小预算让 B站只拉时间线、其余源只拉首页/推荐页。'],
            ['全量检查', '多久跑一次全量目录（含已完结作品）；日常增量只补近期更新。'],
            ['历史天数', '没填日期时，采集从今天往前覆盖多少天。'],
            ['未来天数', '没填日期时，采集向未来覆盖多少天。'],
            ['每轮分页预算', '一轮最多翻多少页；用完后保留游标，下次从断点继续。'],
            ['请求间隔', '两次请求之间等多久；调大更稳，调小更快但更容易被限流。'],
            ['单源超时', '一个数据源一轮最多跑多久；超时保留已完成的分页。'],
            ['详情刷新', 'Bangumi 等详情源多久补一次；太频繁只会重复请求。'],
            ['重试次数', '单次请求失败后的重试上限；只重试可安全重放的 GET。'],
            ['重试间隔', '每次重试前等多久，按次数递增。'],
            ['关注国家', '只影响 TVmaze 的国家电视日历；逗号分隔的大写两位地区码。'],
          ].map(([name, desc]) => (
            <div key={name}>
              <dt className="font-medium text-fg2">{name}</dt>
              <dd className="mt-0.5 leading-relaxed">{desc}</dd>
            </div>
          ))}
        </dl>
      </details>
      <div className="mt-3 flex items-center gap-2">
        <Button
          size="sm"
          variant="primary"
          loading={busy === 'config'}
          disabled={busy === 'config'}
          onClick={() =>
            runBusy('config', async () => {
              // config_set 是整份覆盖：功能开关、内置任务都在别的卡片里即时保存，
              // 这里以最新配置为底，只覆盖本卡片真正编辑的字段，避免把别处的改动静默写回。
              // 取不到就退回草稿——不能因为一次读取失败把保存整块打断。
              const latest = await queryCmd('config_get').catch(() => null);
              const base = latest ?? draft;
              const merged = { ...base, catalog: draft.catalog };
              if ((await runCmd('config_set', { config: merged })) === undefined) return;
              toast('资料库配置已保存并生效（同时写入 data/config.toml）');
              await Promise.all([
                qc.invalidateQueries({ queryKey: ['config'] }),
                qc.invalidateQueries({ queryKey: ['platform-features'] }),
              ]);
            })
          }
        >
          保存配置
        </Button>
        <Button size="sm" variant="ghost" disabled={busy === 'config'} onClick={() => void queryCmd('config_get').then(setDraft)}>
          还原
        </Button>
      </div>
    </Section>
  );
}


/**
 * 「已知限制」：平台侧的硬约束，本应用改不了的，集中说清楚。
 * 文案真源在后端能力表（`app/capability.rs` 的 LIMITS），与矩阵同一处维护——
 * 账号中心的行为一变，限制文案跟着变，不会两边对不上。
 */
function LimitsPane() {
  const matrix = useQuery<CapabilityMatrix>({
    queryKey: ['capabilities'],
    queryFn: () => queryCmd('platform_capabilities'),
    staleTime: 60_000,
  });
  const limits = matrix.data?.limits ?? [];
  return (
    <Section title="已知限制">
      {matrix.isLoading ? (
        <SkeletonBlock rows={6} />
      ) : limits.length === 0 ? (
        <StateBlock
          kind="empty"
          title="没有读到限制清单"
          detail="能力表还没取回来，不代表这些限制不存在。"
          onRetry={() => void matrix.refetch()}
        />
      ) : (
        <div className="flex flex-col gap-1">
          {limits.map((item) => (
            <div key={`${item.scope}-${item.title}`} className="flex flex-col gap-0.5 px-1 py-1.5">
              <div className="flex flex-wrap items-baseline gap-2">
                <span className="rounded bg-hover px-1.5 text-xs text-fg2">{item.scope}</span>
                <span className="text-sm">{item.title}</span>
              </div>
              <p className="text-xs leading-relaxed text-muted">
                {item.detail}
                {item.workaround && ` 怎么做：${item.workaround}`}
              </p>
            </div>
          ))}
        </div>
      )}
    </Section>
  );
}

/**
 * 「网络自检」：国际版链路排障的第一入口（口径与 tools/intl-doctor.ps1 一致）。
 * 三段信息按「要不要动手」排：代理开关 → 端点可达性 → 档案完整性。
 * 端点 401/403 算「通」（链路好、只是没带凭据），5xx/超时才算不通。
 */
function SelfcheckPane() {
  const { busy, run: runBusy } = useBusy();
  const [report, setReport] = useState<SelfcheckReport | null>(null);

  return (
    <Section
      title="网络自检"
      actions={
        <Button size="sm" variant="soft" loading={busy === 'selfcheck'} disabled={busy === 'selfcheck'} onClick={() =>
          runBusy('selfcheck', async () => {
            const report = await runCmd('network_selfcheck');
            if (report !== undefined) setReport(report);
          })
        }>
          {busy === 'selfcheck' ? '检测中…' : '运行自检'}
        </Button>
      }
    >
      {!report && (
        <p className="text-xs text-muted">
          国际版账号报「网络错误」时先跑这里：确认系统代理、三个国际端点与登录档案。
        </p>
      )}
      {report && (
        <div className="flex flex-col gap-1.5 text-xs">
          <div className="flex flex-wrap items-center gap-2">
            <Tag tone={report.proxy_enabled ? 'ok' : 'warn'}>
              {report.proxy_enabled ? '系统代理已开启' : '系统代理未开启'}
            </Tag>
            {report.proxy_server && (
              <span className="font-mono text-muted">{report.proxy_server}</span>
            )}
            {!report.proxy_enabled && (
              <span className="text-muted">国际版直连必然超时——先开代理再测</span>
            )}
          </div>
          {report.endpoints.map((endpoint) => (
            <div key={endpoint.url} className="flex flex-wrap items-center gap-2">
              <Tag tone={endpoint.ok ? 'ok' : 'bad'}>{endpoint.ok ? '可达' : '不通'}</Tag>
              <Hint className="font-mono" content={endpoint.url}>
                {endpoint.url.replace('https://', '').replace(/\/$/, '')}
              </Hint>
              <span className="text-muted">{endpoint.detail}</span>
            </div>
          ))}
          {report.profiles.length > 0 && (
            <>
              <div className="mt-1 font-medium text-fg2">WorkBuddy 登录态档案</div>
              {report.profiles.map((profile) => (
                <div key={profile.label} className="flex flex-wrap items-center gap-2">
                  <Tag tone={profile.complete ? 'ok' : profile.tmp_only ? 'muted' : 'bad'}>
                    {profile.complete ? '完整' : profile.tmp_only ? '待认领' : '缺件'}
                  </Tag>
                  <span className="font-mono text-muted">{profile.label}</span>
                  {profile.tmp_only && (
                    <span className="text-muted">下次切换自动认领，不用管</span>
                  )}
                  {!profile.complete && !profile.tmp_only && (
                    <span className="text-muted">在客户端登录一次该账号即可修复</span>
                  )}
                </div>
              ))}
            </>
          )}
        </div>
      )}
    </Section>
  );
}

/**
 * 「运行与存储」：只放「要不要动手」的结论与运行细节，不重复别页已有的信息。
 * 数据目录逐项占用与健康报告合在一张卡，一个入口看全。
 */
function RuntimePane() {
  const health = useQuery<HealthReport>({
    queryKey: ['health'],
    queryFn: () => queryCmd('system_health'),
    retry: 1,
    retryDelay: 6_000,
    refetchInterval: (query) => (query.state.error ? 300_000 : 60_000),
  });
  const space = useQuery<SpaceReport>({
    queryKey: ['space'],
    queryFn: () => queryCmd('maintenance_space'),
  });
  const report = health.data;
  const failed = health.isError || space.isError;

  return (
    <Section
      title="运行与存储"
      note={space.data ? `合计 ${fmtSize(space.data.total)}` : undefined}
      actions={
        <Button size="sm" onClick={() => void runCmd('maintenance_open_data')}>
          打开数据目录
        </Button>
      }
    >
      {/* 读失败必须显示原因：这里以前只画骨架/空列表，接口一报错就整块空白，看着像没数据 */}
      {failed && (
        <p className="text-xs text-bad">
          读取失败：
          {String((health.error ?? space.error)?.message ?? '未知错误')}
          <button
            type="button"
            className="ml-2 cursor-pointer underline underline-offset-2"
            onClick={() => {
              void health.refetch();
              void space.refetch();
            }}
          >
            重试
          </button>
        </p>
      )}

      {report && (
        <dl className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
          <dt className="text-muted">数据目录</dt>
          <Tooltip content={report.data_dir}>
            <dd className="truncate font-mono">{report.data_dir}</dd>
          </Tooltip>
          <dt className="text-muted">平台</dt>
          <dd className="flex flex-wrap gap-1">
            {report.platforms.map((platform) => (
              <span
                key={platform.platform}
                className={
                  platform.failing > 0
                    ? 'rounded bg-bad/15 px-1 text-bad'
                    : 'rounded bg-hover px-1 text-fg2'
                }
              >
                {platform.label} {platform.accounts}
                {platform.failing > 0 ? ` · 失败 ${platform.failing}` : ''}
              </span>
            ))}
          </dd>
        </dl>
      )}

      <div className="mt-2 border-t border-line pt-1">
        {space.data && (
          <p className="py-1 text-xs text-muted">
            数据目录：<span className="font-mono text-fg2">{space.data.root}</span>
          </p>
        )}
        {space.isLoading && <SkeletonBlock rows={3} />}
        {space.data && space.data.entries.length === 0 && (
          <p className="py-1 text-xs text-muted">数据目录还没有可统计的内容。</p>
        )}
        {(space.data?.entries ?? []).map((entry) => (
          <div
            key={entry.name}
            className="flex items-center gap-2 border-b border-line px-1 py-1 text-sm last:border-b-0"
          >
            <Hint className="flex-1 truncate" content={entry.path}>
              {entry.name}
            </Hint>
            <span className="tabular-nums text-muted">{fmtSize(entry.size)}</span>
          </div>
        ))}
      </div>
    </Section>
  );
}

function MaintenancePane() {
  const qc = useQueryClient();
  const { busy, run: runBusy } = useBusy();
  const trash = useQuery<SpaceEntry[]>({
    queryKey: ['maint-trash'],
    queryFn: () => queryCmd('maintenance_trash'),
  });
  // 批次明细收进对话框：设置页只留一行摘要
  const [trashOpen, setTrashOpen] = useState(false);
  return (
    <div className="flex min-w-0 flex-col gap-5">
      {/* 摘要行：批次明细与逐批删除收进对话框，设置页不再被回收站列表撑高 */}
      <Section
        title="平台技能回收站"
        note={
          (trash.isError
            ? '读取失败'
            : (trash.data ?? []).length > 0
              ? `${(trash.data ?? []).length} 个批次 · 共 ${fmtSize((trash.data ?? []).reduce((sum, batch) => sum + batch.size, 0))}`
              : '空的') + ' · 移除技能时副本先进这里，确认后再清空；会话删除不进回收站'
        }
        actions={
          (trash.data ?? []).length > 0 && (
            <>
              <Button size="sm" onClick={() => setTrashOpen(true)}>
                查看批次
              </Button>
              <Button
                size="sm"
                variant="danger"
                loading={busy === 'purge'}
                disabled={!!busy}
                onClick={() =>
                  runBusy('purge', async () => {
                    if (!(await confirmAction({ title: '确认操作', message: '清空整个回收站？不可恢复。', danger: true }))) return;
                    const bytes = await runCmd('maintenance_purge_trash', { tag: null });
                    if (bytes === undefined) return;
                    toast(`已释放 ${fmtSize(bytes)}`);
                    qc.invalidateQueries({ queryKey: ['maint-trash'] });
                    qc.invalidateQueries({ queryKey: ['space'] });
                  })
                }
              >
                清空
              </Button>
            </>
          )
        }
      />

      <Dialog
        open={trashOpen}
        title="平台技能回收站"
        subtitle="移除平台技能时副本先放这里；会话删除不进回收站"
        onClose={() => setTrashOpen(false)}
        wide
        footer={
          <>
            {(trash.data ?? []).length > 0 && (
              <Button
                variant="danger"
                loading={busy === 'purge'}
                disabled={!!busy}
                onClick={() =>
                  runBusy('purge', async () => {
                    if (!(await confirmAction({ title: '确认操作', message: '清空整个回收站？不可恢复。', danger: true }))) return;

                      const bytes = await runCmd('maintenance_purge_trash', { tag: null });

                      if (bytes === undefined) return;
                      toast(`已释放 ${fmtSize(bytes)}`);
                      qc.invalidateQueries({ queryKey: ['maint-trash'] });
                      qc.invalidateQueries({ queryKey: ['space'] });

                  })
                }
              >
                清空回收站
              </Button>
            )}
            <Button onClick={() => setTrashOpen(false)}>关闭</Button>
          </>
        }
      >
        {(trash.data ?? []).length === 0 && <p className="text-sm text-muted">空的。</p>}
        {(trash.data ?? []).map((batch) => (
          <div key={batch.path} className="flex items-center gap-2 border-b border-line px-1 py-1.5 text-sm last:border-b-0">
            <Hint className="flex-1 truncate font-mono text-xs" content={batch.path}>{batch.name}</Hint>
            <span className="tabular-nums text-muted">{fmtSize(batch.size)}</span>
            <Button
              size="sm"
              variant="danger"
              loading={busy === `purge:${batch.name}`}
              disabled={!!busy}
              onClick={() =>
                runBusy(`purge:${batch.name}`, async () => {
                  if (!(await confirmAction({ title: '确认操作', message: `彻底删除批次 ${batch.name}？不可恢复。`, danger: true }))) return;

                    const bytes = await runCmd('maintenance_purge_trash', { tag: batch.name });

                    if (bytes === undefined) return;
                    toast(`已释放 ${fmtSize(bytes)}`);
                    qc.invalidateQueries({ queryKey: ['maint-trash'] });
                    qc.invalidateQueries({ queryKey: ['space'] });

                })
              }
            >
              删除
            </Button>
          </div>
        ))}
      </Dialog>

    </div>
  );
}

