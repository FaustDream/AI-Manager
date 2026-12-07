// ZCode 账号库：工具栏 + 行为设置 + 账号卡片列表。自包含，由账号中心页面直接摆进内容槽。
//
// 这一层是命令与事件的唯一出口：卡片的动作、设置开关、自动领取的验证请求都从这里发出；
// 忙碌锁（useBusy）只在这里有一个——一次只能跑一个动作，卡片与工具栏共用同一把锁，
// 所以卡片自己不发命令，只经回调表达意图。
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { Power, RefreshCw, Save, Settings2, UserPlus } from 'lucide-react';
import {
  Button,
  cn,
  Field,
  Input,
  Notice,
  StateBlock,
  Switch,
  Tag,
  confirmAction,
  toast,
} from '@/components/ui';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { errText } from '@/lib/ipc';
import { listen } from '@/lib/events';
import { useProgress } from '@/lib/progress';
import type {
  AccountView,
  ClaimPlan,
  Schedule,
  ZcodeLoginStart,
  ZcodeSettings,
} from '@/lib/types';
import { ZcodeCard } from './ZcodeCard';
import { returnCaptcha, setCaptchaHandler } from './ZcodeCaptchaBridge';
import {
  ZcodeCaptchaDialog,
  type ZcodeCaptchaResult,
  type ZcodeCaptchaTarget,
} from './ZcodeCaptchaDialog';
import { ZcodeLoginDialog, type ZcodeLoginResult } from './ZcodeLoginDialog';
import { zcodePlansKey, useZcodeState } from './use-zcode-state';
import {
  captureText,
  claimResultText,
  eligibilitySummary,
  isLegacyZcodeRow,
  proxyUrlError,
  quotaRefreshText,
  switchSummary,
  zcodeDisplayName,
  zcodeStatus,
} from './zcode-format';

const ZCODE_SETTINGS_KEY = ['zcode-settings'] as const;
/** 自动领取 = 定时任务里 id 为 `zcode` 的那一条 */
const AUTO_CLAIM_SCHEDULE_ID = 'zcode';
/**
 * 自动领取成功后的结果提示先等一小会儿：全局事件桥会弹后端推来的 `zcode:claim` 汇总，
 * 等到了就不重复报，没等到（比如那一轮已经先超时收尾）再自己报，保证结果一定有人提示。
 */
const AUTO_RESULT_WAIT_MS = 1_500;

type QueuedCaptcha = ZcodeCaptchaTarget & { key: number };

export interface ZcodeGroupProps {
  /** 账号库里属于 ZCode 的行（调用方按平台过滤好传入，顺序沿用账号列表） */
  rows: AccountView[];
  /** 父级的忙碌键：非空 = 页面上别的动作正在跑，这一组的按钮全部禁用 */
  busyKey?: string | null;
  /**
   * 「领取活动」的功能开关，与账号中心其余入口同一套判据：
   * 平台总闸关 = 活动与自动领取的入口都不显示；账号开关关 = 该账号的领取按钮置灰。
   */
  claimGate?: { platform: boolean; account: (iid: string) => boolean };
  /** 账号库被这一组改动后（保存登录 / 添加 / 改名 / 删除 / 切换）通知调用方，由它刷新自己关心的查询 */
  onAccountsChanged?: () => void;
  /**
   * 本组有动作在途时把忙碌键交给调用方：组头「重扫客户端」、工具条「刷新凭据」「批量轮换」
   * 都会改写客户端登录态，不能和切换 / 保存登录并发。结束时回传 null。
   */
  onBusyChange?: (busy: string | null) => void;
  /** 打开账号详情（领取记录在那里看）；不传则卡片上没有这个入口 */
  onOpenDetail?: (row: AccountView) => void;
  className?: string;
}

export default function ZcodeGroup({
  rows,
  busyKey,
  claimGate,
  onAccountsChanged,
  onBusyChange,
  onOpenDetail,
  className,
}: ZcodeGroupProps) {
  const qc = useQueryClient();
  const { busy, run } = useBusy();
  const { state, error: stateError, refresh, apply } = useZcodeState();
  const progress = useProgress('zcode_eligibility');
  const autoId = useId();
  const hotId = useId();
  const proxyId = useId();

  const claimAllowed = claimGate?.platform ?? true;
  const rowClaimAllowed = (iid: string) => claimGate?.account(iid) ?? true;
  // 行为设置默认收起：多数时候用不上，常驻展开会把账号卡片挤出首屏
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [login, setLogin] = useState<ZcodeLoginStart | null>(null);
  const [captchaQueue, setCaptchaQueue] = useState<QueuedCaptcha[]>([]);
  const captchaSeq = useRef(0);
  // 卸载时要把还没处理的验证请求交还全局兜底，清理函数里读不到最新的 state，所以镜像一份
  const captchaQueueRef = useRef(captchaQueue);
  captchaQueueRef.current = captchaQueue;
  // 等待全局提示的自动领取结果提示；0 = 没有在等
  const autoResultToast = useRef(0);
  // 代理地址输入框的草稿；null = 跟随已保存的值
  const [proxyDraft, setProxyDraft] = useState<string | null>(null);
  // 登录弹窗开着时整组也上锁：后端同一时刻只接一个登录流程，不能再点一次「添加账号」
  const locked = !!busy || !!busyKey || login !== null;

  const settings = useQuery<ZcodeSettings>({
    queryKey: ZCODE_SETTINGS_KEY,
    queryFn: () => queryCmd('zcode_settings'),
  });
  // 与「账号配置」的定时任务卡片共用同一个键：两边看到的是同一份任务列表，改一处同时更新
  const schedules = useQuery<Schedule[]>({
    queryKey: ['schedules'],
    queryFn: () => queryCmd('schedule_list'),
  });
  const autoClaim = schedules.data?.find((item) => item.id === AUTO_CLAIM_SCHEDULE_ID) ?? null;

  const entries = useMemo(
    () => rows.map((row) => ({ row, legacy: isLegacyZcodeRow(row) })),
    [rows],
  );
  // 常驻探测每个非旧记录账号的可领套餐：卡片据此给出领取入口；查询只读，不改资格状态
  const planQueries = useQueries({
    queries: entries.map(({ row, legacy }) => ({
      queryKey: zcodePlansKey(row.iid),
      queryFn: () => queryCmd('zcode_claim_plans', { iid: row.iid }),
      // 平台总闸关掉时不去打平台查询：没人看着的时候不该有后台请求
      enabled: claimAllowed && !legacy,
      retry: false,
      staleTime: 0,
    })),
  });
  // 「刷新资格」逐个向平台上报激活，是活动领取的一环：只对账号开关开着的非旧记录行做
  const eligibilityTargets = useMemo(
    () =>
      entries
        .filter(({ row, legacy }) => !legacy && (claimGate?.account(row.iid) ?? true))
        .map(({ row }) => row.iid),
    [entries, claimGate],
  );
  const plansOf = (index: number): ClaimPlan[] => planQueries[index]?.data ?? [];

  const status = zcodeStatus(state);
  const canCapture = !!state && state.live_logged_in;
  const eligibilityLabel =
    busy === 'eligibility' && progress && progress.total > 0
      ? `刷新资格 ${Math.min(progress.done, progress.total)}/${progress.total}`
      : '刷新资格';

  /** 让账号列表重取，并把变化通知调用方（它可能还关心「当前登录」之类的查询）。 */
  const accountsChanged = () => {
    void qc.invalidateQueries({ queryKey: ['accounts'] });
    onAccountsChanged?.();
  };

  /** 领取后立刻重查这一个账号：让卡片上的领取入口尽快消失，不必等整页失效。 */
  const reloadPlans = (iid: string) => {
    void queryCmd('zcode_claim_plans', { iid })
      .then((plans) => qc.setQueryData(zcodePlansKey(iid), plans))
      .catch(() => {});
  };

  // ---- 事件 ----

  // 自动领取的汇总结果全局事件桥已经弹过提示：这里只让列表跟上，并接住延迟提示的去重
  useEffect(() => {
    let alive = true;
    const un = listen<string>('zcode:claim', () => {
      if (!alive) return;
      window.clearTimeout(autoResultToast.current);
      void qc.invalidateQueries({ queryKey: ['accounts'] });
    });
    return () => {
      alive = false;
      window.clearTimeout(autoResultToast.current);
      void un.then((fn) => fn()).catch(() => {});
    };
  }, [qc]);

  // 自动领取的后半段：后端需要界面完成一次安全验证，收到就打开验证码弹窗并提交领取。
  // 事件由全局的 ZcodeCaptchaBridge 接住再转到这里——用户停在别的页面时它自己兜底。
  useEffect(
    () =>
      setCaptchaHandler((target) => {
        setCaptchaQueue((queue) => [...queue, { ...target, key: ++captchaSeq.current }]);
      }),
    [],
  );

  // 卸载时还没处理的验证请求交还全局兜底：否则这次自动领取会白白等到过期
  useEffect(
    () => () => {
      for (const { key: _key, ...target } of captchaQueueRef.current) returnCaptcha(target);
    },
    [],
  );

  // 忙碌键交给页面：回传的是本组自己的动作，页面再并进整页的锁
  const onBusyChangeRef = useRef(onBusyChange);
  onBusyChangeRef.current = onBusyChange;
  useEffect(() => {
    onBusyChangeRef.current?.(busy);
    return () => onBusyChangeRef.current?.(null);
  }, [busy]);

  // ---- 动作 ----

  const capture = () =>
    run('capture', async () => {
      const result = await runCmd('zcode_capture', { name: null });
      if (result === undefined) return;
      toast(captureText(result));
      accountsChanged();
      // 当前登录是否已在库里的判定变了，「有未保存的登录」的标记要跟着走
      refresh();
    });

  const refreshEligibility = () =>
    run('eligibility', async () => {
      if (eligibilityTargets.length === 0) return;
      // 只点名账号开关开着的行；冷却由服务端计，这里只把它的话术说准
      const list = await runCmd('zcode_refresh_eligibility', { iids: eligibilityTargets }, {
        hint: { rate_limited: '刷新资格有 60 秒冷却，等一分钟再试' },
      });
      if (list === undefined) return;
      // 刷新失败的账号查到的「无可领」不可信，不拿它盖掉上一次查到的可领套餐
      for (const item of list) {
        if (!item.error) qc.setQueryData(zcodePlansKey(item.iid), item.plans ?? []);
      }
      if (list.length > 0) toast(eligibilitySummary(list));
    });

  const kill = async () => {
    if (busy) return;
    const ok = await confirmAction({
      title: '关闭 ZCode？',
      message: '会直接结束 ZCode 客户端进程，客户端里没保存的工作会丢失。',
      danger: true,
      okText: '关闭',
    });
    if (!ok) return;
    await run('kill', async () => {
      const next = await runCmd('zcode_kill');
      if (next === undefined) return;
      apply(next);
      // 命令成功只说明结束进程的指令发出去了，关没关掉以返回的运行现状为准
      toast(next.zcode_running ? '已请求关闭，但 ZCode 仍在运行' : '已关闭 ZCode');
    });
  };

  const startLogin = (provider: 'bigmodel' | 'zai') =>
    run('login-start', async () => {
      const start = await runCmd('zcode_login_start', { provider });
      if (start !== undefined) setLogin(start);
    });

  const onLoginDone = (result: ZcodeLoginResult) => {
    setLogin(null);
    if (result.kind === 'added' || result.kind === 'duplicate') accountsChanged();
  };

  const toggleAutoClaim = (next: boolean) =>
    run('auto-claim', async () => {
      if (!autoClaim) return;
      // 只改启停，任务的频率与动作原样带回
      const saved = await runCmd('schedule_save', { input: { ...autoClaim, enabled: next } });
      if (saved === undefined) return;
      void qc.invalidateQueries({ queryKey: ['schedules'] });
      toast(next ? '已开启自动领取' : '已关闭自动领取');
    });

  const saveSettings = (patch: Partial<ZcodeSettings>, key: string, done: string) =>
    run(key, async () => {
      const current = settings.data;
      if (!current) return;
      const saved = await runCmd('zcode_settings_set', { input: { ...current, ...patch } });
      if (saved === undefined) return;
      qc.setQueryData(ZCODE_SETTINGS_KEY, saved);
      // 只有地址真的存进去了才丢草稿：切一下热切换不该把没保存的代理地址冲掉
      if ('auth_proxy_url' in patch) setProxyDraft(null);
      // 「切换」要不要先关客户端，读的是运行现状里的热切换开关：设置变了就让现状跟着重读
      refresh();
      toast(done);
    });

  const savedProxyUrl = settings.data?.auth_proxy_url ?? '';
  const proxyInput = proxyDraft ?? savedProxyUrl;
  const proxyError = proxyUrlError(proxyInput);
  const proxyDirty = proxyInput.trim() !== savedProxyUrl.trim();

  const saveProxy = () => {
    if (proxyError || !proxyDirty) return;
    void saveSettings({ auth_proxy_url: proxyInput.trim() || null }, 'settings:proxy-url', '代理地址已保存');
  };

  const toggleProxy = (next: boolean) => {
    const current = settings.data;
    if (!current) return;
    // 用户常常先填好地址再开开关：地址合法就一起存，非法就沿用已保存的（错误已在输入框下显示）
    const draft = proxyInput.trim();
    const url = !proxyError && draft ? draft : current.auth_proxy_url;
    void saveSettings(
      { auth_proxy_on: next, auth_proxy_url: url },
      'settings:proxy',
      next ? '已开启：添加账号的登录窗口走代理' : '已关闭授权登录走代理',
    );
  };

  const refreshQuota = (row: AccountView) =>
    run(`quota:${row.iid}`, async () => {
      const report = await runCmd('zcode_quota_refresh', { iids: [row.iid] });
      if (report === undefined) return;
      toast(quotaRefreshText(report));
      // 额度快照挂在账号行上：等列表真正重取完再松开忙碌态，提示与屏幕才是同一份读数
      await qc.invalidateQueries({ queryKey: ['accounts'] });
    });

  const rename = async (row: AccountView, alias: string) => {
    if (busy) return false;
    let ok = false;
    await run(`rename:${row.iid}`, async () => {
      if ((await runCmd('account_set_alias', { iid: row.iid, alias })) === undefined) return;
      ok = true;
      toast(alias ? `已改名为「${alias}」` : '已恢复显示原始昵称');
      void qc.invalidateQueries({ queryKey: ['accounts'] });
      onAccountsChanged?.();
    });
    return ok;
  };

  const remove = async (row: AccountView) => {
    if (busy) return;
    const ok = await confirmAction({
      title: `从账号库移除「${zcodeDisplayName(row)}」？`,
      message: '只删账号库里的这一条，客户端里的登录态不动。',
      danger: true,
      okText: '移除',
    });
    if (!ok) return;
    await run(`delete:${row.iid}`, async () => {
      const removed = await runCmd('account_delete', { iid: row.iid });
      if (removed === undefined) return;
      if (!removed) toast('这条账号已经不在账号库里了');
      qc.removeQueries({ queryKey: zcodePlansKey(row.iid) });
      await qc.invalidateQueries({ queryKey: ['accounts'] });
      onAccountsChanged?.();
    });
  };

  const switchTo = async (row: AccountView) => {
    if (busy || !state) return;
    let force = false;
    // 设置里的值比运行现状新（刚改完设置时现状可能还没推过来），有设置就以设置为准
    const hotSwitch = settings.data?.hot_switch ?? state.hot_switch;
    if (state.zcode_running && !hotSwitch) {
      const ok = await confirmAction({
        title: `切换到「${zcodeDisplayName(row)}」？`,
        message:
          'ZCode 正在运行，且没有开启热切换：切换需要先关闭 ZCode，客户端里没保存的工作会丢失。\n' +
          '可以在工具条的「设置」里开启「热切换」，之后运行中也能直接切换。',
        danger: true,
        okText: '关闭并切换',
      });
      if (!ok) return;
      force = true;
    }
    await run(`switch:${row.iid}`, async () => {
      const report = await runCmd('zcode_switch', { iid: row.iid, force });
      if (report === undefined) return;
      toast(switchSummary(report));
      // 当前登录变了：卡片上的「当前」标记靠它
      refresh();
      await qc.invalidateQueries({ queryKey: ['accounts'] });
      onAccountsChanged?.();
    });
  };

  const openClaim = (row: AccountView, plan: ClaimPlan) => {
    if (locked) return;
    const item: QueuedCaptcha = {
      key: ++captchaSeq.current,
      iid: row.iid,
      planId: plan.plan_id,
      planName: plan.name || plan.plan_id,
      accountName: zcodeDisplayName(row),
      auto: false,
      expiresAt: null,
    };
    setCaptchaQueue((queue) => [...queue, item]);
  };

  /** 卡片上的「领取」直接取首个可领套餐：只有一个活动，不再弹面板让人挑。 */
  const onClaim = (row: AccountView, plan: ClaimPlan) => openClaim(row, plan);

  const onCaptchaDone = (item: QueuedCaptcha, result: ZcodeCaptchaResult) => {
    setCaptchaQueue((queue) => queue.filter((one) => one.key !== item.key));
    if (result.kind !== 'claimed') return;
    reloadPlans(item.iid);
    void qc.invalidateQueries({ queryKey: ['accounts'] });
    if (!item.auto) {
      toast(claimResultText(result.outcome, item.accountName));
      return;
    }
    const text = claimResultText(result.outcome, item.accountName);
    window.clearTimeout(autoResultToast.current);
    autoResultToast.current = window.setTimeout(() => {
      autoResultToast.current = 0;
      toast(`ZCode 自动领取：${text}`);
    }, AUTO_RESULT_WAIT_MS);
  };

  const currentCaptcha = captchaQueue[0] ?? null;
  const autoClaimMissing = schedules.isSuccess && !autoClaim;

  return (
    <div className={cn('flex min-w-0 flex-col gap-3', className)}>
      {/* 工具栏：状态胶囊 + 动作。客户端没在跑时不摆「关闭 ZCode」，免得留一个永远灰着的按钮 */}
      <div className="flex flex-wrap items-center gap-1.5">
        <span
          role="status"
          className="inline-flex h-8 shrink-0 items-center gap-2 rounded-full border border-line px-3 text-xs font-medium text-fg"
        >
          {status.tone === 'ok' && <span aria-hidden className="h-1.5 w-1.5 rounded-full bg-ok" />}
          {status.tone === 'muted' && (
            <span aria-hidden className="h-1.5 w-1.5 rounded-full border border-muted" />
          )}
          {status.text}
        </span>
        {status.unsaved && (
          <Tag tone="warn" dot>
            有未保存的登录
          </Tag>
        )}

        {/* 有未保存的登录时，这颗就是此刻该点的那颗：给次强调，其余时候与旁边的一样 */}
        <Button
          variant={status.unsaved ? 'soft' : 'default'}
          loading={busy === 'capture'}
          disabled={locked || !canCapture}
          onClick={() => void capture()}
        >
          <Save size={16} />
          保存登录
        </Button>
        {claimAllowed && (
          <>
            <Button
              loading={busy === 'eligibility'}
              disabled={locked || eligibilityTargets.length === 0}
              onClick={() => void refreshEligibility()}
            >
              <RefreshCw size={16} />
              {eligibilityLabel}
            </Button>
            <div className="inline-flex h-8 items-center gap-2 pl-1">
              <Switch
                id={autoId}
                size="sm"
                checked={autoClaim?.enabled ?? false}
                disabled={locked || !autoClaim}
                onCheckedChange={(next) => void toggleAutoClaim(next)}
                label="自动领取"
              />
              <label htmlFor={autoId} className="cursor-pointer text-xs font-medium text-fg">
                自动领取
              </label>
            </div>
          </>
        )}
        {/* 两种登录方式直接摆出来：国内 / 国际是两套账号，收进下拉菜单里等于只看得到一个入口 */}
        <Button
          aria-label="添加国内版 ZCode 账号（BigModel）"
          loading={busy === 'login-start'}
          disabled={locked}
          onClick={() => void startLogin('bigmodel')}
        >
          <UserPlus size={16} />
          添加国内版
        </Button>
        <Button
          aria-label="添加国际版 ZCode 账号（z.ai）"
          loading={busy === 'login-start'}
          disabled={locked}
          onClick={() => void startLogin('zai')}
        >
          <UserPlus size={16} />
          添加国际版
        </Button>
        {state?.zcode_running && (
          <Button loading={busy === 'kill'} disabled={locked} onClick={() => void kill()}>
            <Power size={16} />
            关闭 ZCode
          </Button>
        )}
        <Button
          className="ml-auto"
          aria-pressed={settingsOpen}
          disabled={locked}
          onClick={() => setSettingsOpen((open) => !open)}
        >
          <Settings2 size={16} />
          设置
        </Button>
      </div>
      {claimAllowed && (
        <p className="text-xs text-muted">
          自动领取：开启后定时检测可领套餐并领取；需要安全验证时会在这里弹出。
          {autoClaimMissing && (
            <span className="text-bad-strong"> 没有找到自动领取的定时任务，暂时开不了。</span>
          )}
        </p>
      )}

      {stateError && (
        <Notice tone="bad">
          <p>读取 ZCode 状态失败，切换登录与保存登录暂时用不了。</p>
          <p className="mt-1 whitespace-pre-wrap break-all">{errText(stateError)}</p>
          <div className="mt-2">
            <Button size="sm" onClick={() => refresh()}>
              重试
            </Button>
          </div>
        </Notice>
      )}

      {/* 行为设置：说明直接写成可见文字，不藏在悬停气泡里 */}
      {settingsOpen && (
        <div className="view-enter grid gap-x-8 gap-y-4 rounded-xl border border-line bg-bg p-3 shadow-card lg:grid-cols-2">
          <div className="flex min-w-0 items-start gap-3">
            <Switch
              id={hotId}
              checked={settings.data?.hot_switch ?? false}
              disabled={locked || !settings.data}
              onCheckedChange={(next) =>
                void saveSettings(
                  { hot_switch: next },
                  'settings:hot',
                  next ? '已开启热切换' : '已关闭热切换',
                )
              }
              label="热切换"
            />
            <div className="min-w-0">
              <label htmlFor={hotId} className="cursor-pointer text-sm font-medium text-fg">
                热切换
              </label>
              <p className="mt-0.5 text-xs text-muted">
                客户端运行中直接替换登录态、不重启；已打开的会话仍用原账号。
              </p>
            </div>
          </div>

          <div className="flex min-w-0 items-start gap-3">
            <Switch
              id={proxyId}
              checked={settings.data?.auth_proxy_on ?? false}
              disabled={locked || !settings.data}
              onCheckedChange={(next) => void toggleProxy(next)}
              label="授权登录走代理"
            />
            <div className="min-w-0 flex-1">
              <label htmlFor={proxyId} className="cursor-pointer text-sm font-medium text-fg">
                授权登录走代理
              </label>
              <p className="mt-0.5 text-xs text-muted">
                仅「添加国内版 / 添加国际版」的登录窗口走此代理，其余流量不变。
              </p>
              <Field
                label="代理地址"
                hint="不支持账号密码；清空后保存即删除地址。"
                error={proxyError ?? undefined}
                htmlFor={`${proxyId}-url`}
                className="mt-2"
              >
                <div className="flex items-center gap-2">
                  <Input
                    id={`${proxyId}-url`}
                    value={proxyInput}
                    placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080"
                    spellCheck={false}
                    disabled={locked || !settings.data}
                    onChange={(e) => setProxyDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') saveProxy();
                    }}
                    className="min-w-0 flex-1"
                  />
                  <Button
                    size="sm"
                    loading={busy === 'settings:proxy-url'}
                    disabled={locked || !proxyDirty || !!proxyError}
                    onClick={saveProxy}
                  >
                    保存
                  </Button>
                </div>
              </Field>
            </div>
          </div>
        </div>
      )}

      {rows.length === 0 ? (
        <div className="rounded-xl bg-bg shadow-card">
          <StateBlock
            kind="empty"
            title="ZCode 账号库还是空的"
            detail="登录国内版或国际版账号；ZCode 客户端里已经登录的话，点工具栏的「保存登录」存进来。"
            action={
              <>
                <Button
                  size="sm"
                  loading={busy === 'login-start'}
                  disabled={locked}
                  onClick={() => void startLogin('bigmodel')}
                >
                  添加国内版
                </Button>
                <Button
                  size="sm"
                  loading={busy === 'login-start'}
                  disabled={locked}
                  onClick={() => void startLogin('zai')}
                >
                  添加国际版
                </Button>
              </>
            }
          />
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
          {entries.map(({ row }, at) => (
            <ZcodeCard
              key={row.iid}
              row={row}
              state={state ?? null}
              claimPlans={claimAllowed && rowClaimAllowed(row.iid) ? plansOf(at) : []}
              onClaim={onClaim}
              claimBusy={captchaQueue.length > 0}
              busyKey={busy}
              onRefreshQuota={refreshQuota}
              onRename={rename}
              onDelete={(target) => void remove(target)}
              onSwitch={(target) => void switchTo(target)}
              onOpenDetail={onOpenDetail}
            />
          ))}
        </div>
      )}

      <ZcodeLoginDialog start={login} onDone={onLoginDone} />

      {/* 每换一个请求换一次 key：SDK 绑定的必须是这次新挂载的节点 */}
      {currentCaptcha && (
        <ZcodeCaptchaDialog
          key={currentCaptcha.key}
          request={currentCaptcha}
          onDone={(result) => onCaptchaDone(currentCaptcha, result)}
        />
      )}
    </div>
  );
}
