// 账号中心：账号列表 + 并入的「用量」「账号配置」「技能与 MCP」三个子标签，一级导航只留这一个入口。
//
// 这一层只做两件事：
//   1. 备齐四个标签的挂载位，数据口径与查询键保持原样；
//   2. 按当前主题从 skins 注册表取骨架，页面不写死区块顺序。
//
// 并入的页面各自成 chunk：它们的 manifest 标了 hidden，不再占导航位，
// 但页面组件原样复用——首次切到才加载（不拖慢账号列表首屏），之后保持挂载只隐藏。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { confirmAction } from '@/components/ui/confirm';
import { usePlatformCapabilities } from '@/lib/capabilities';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { errKind, errText } from '@/lib/ipc';
import { listen } from '@/lib/events';
import { StateBlock } from '@/components/ui/form';
import { Tabs } from '@/components/ui/tabs';
import { toast } from '@/components/ui/toast';
import { fmtMs } from '@/lib/format';
import {
  FEATURE_RESTORE,
  FEATURE_SWITCH,
  FEATURE_SWITCH_IDE,
  FEATURE_SWITCH_IDEA,
  featurePlatform,
  usePlatformFeatures,
} from '@/lib/features';
import type { AccountView, EffectiveTask, FeatureGates, RotationReport } from '@/lib/types';
import { AccountDetailDialog } from './detail';
import { RestoreDialog, SwitchDialog } from './actions';
import { AccountList, type AccountListProps } from './list';
import { AddAccountDialog, AccountToolbar, ReauthDialog } from './toolbar';
import { moveBy, useRowDrag } from './use-row-drag';
import { moveGroupBy, useGroupDrag } from './use-group-drag';
import { groupAccounts, type AccountGroup } from './platform-presentation';
import { getAccountLayout } from '@/app/skins/registry';
import { useThemeChoice } from '@/lib/theme';
import { usePersistedChoice } from '@/lib/ui-state';

type CenterTab = 'accounts' | 'usage' | 'config' | 'hub';
const CENTER_TABS: readonly CenterTab[] = ['accounts', 'usage', 'config', 'hub'];

const UsagePage = lazy(() => import('./usage'));
const AccountConfigPage = lazy(() => import('@/capabilities/account-config/page'));
const HubPage = lazy(() => import('@/capabilities/hub/page'));

/** chunk 首次加载只给一条细提示，不拿 8 行骨架占住整个切换过程。 */
function TabChunkLoading() {
  return (
    <div className="flex items-center gap-2 px-1 py-2 text-xs text-muted" role="status">
      <span className="skeleton-in h-1 w-10 animate-pulse rounded-full bg-line-strong" aria-hidden />
      正在加载页面…
    </div>
  );
}

/** 轮换结果只给一句汇总：逐号的明细留在日志里，提示不铺列表。 */
function rotationSummary(r: RotationReport): string {
  return (
    `轮换完成：共 ${r.total} · 切换 ${r.switched} · 失败 ${r.failed} · 跳过 ${r.skipped}` +
    `${r.restored ? ' · 已切回原账号' : ''} · ${fmtMs(r.ms)}`
  );
}

export default function AccountCenterPage() {
  const qc = useQueryClient();
  const accounts = useQuery<AccountView[]>({
    queryKey: ['accounts'],
    queryFn: () => queryCmd('account_list'),
  });
  const current = useQuery<string[]>({
    queryKey: ['current'],
    queryFn: () => queryCmd('account_current'),
  });
  // 现在能被切到客户端的账号：网页登录的账号没有登录态档案，切按钮直接禁用
  const switchable = useQuery<string[]>({
    queryKey: ['switchable'],
    queryFn: () => queryCmd('account_switchable'),
  });

  const [selected, setSelected] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [switchTarget, setSwitchTarget] = useState<AccountView | null>(null);
  const [restoreTarget, setRestoreTarget] = useState<AccountView | null>(null);
  // 重新授权的逐号流程：只接受单个账号，没有批量入口，只能成功一个推进一个；
  // 重扫客户端与刷新全部额度另走真正的批量命令。
  const [groupFlow, setGroupFlow] = useState<{ rows: AccountView[] } | null>(null);
  const flowRow = groupFlow?.rows[0] ?? null;
  const flowDone = useRef(false);
  // 切换成功的行留一小段高光：动画结束就清掉，行回到普通的「当前账号」底色
  const [switchedIid, setSwitchedIid] = useState<string | null>(null);
  // 查询失败是运行时状态：接口这轮报错就标红，成功后自动消失，不落库
  const [queryErrors, setQueryErrors] = useState<Record<string, string>>({});
  const rows = accounts.data ?? [];

  // 列表顺序就是后端保存的 sort_order：用户手动拖到哪，下次打开还在哪。
  // 页面不设筛选/排序入口：账号不多时它们只是占一行，拖拽已经能表达人工顺序。
  const selectedRow = rows.find((r) => r.iid === selected) ?? null;
  const currentSet = useMemo(() => new Set(current.data ?? []), [current.data]);
  const switchableSet = useMemo(() => new Set(switchable.data ?? []), [switchable.data]);
  // 哪个软件显示哪个入口（切换 / 恢复对话 / 签到）由设置页决定，页面不再写平台名单
  const features = usePlatformFeatures();
  // 按钮是否存在由平台能力表决定；两版 WorkBuddy 按 iid 拆开后再查
  const capabilities = usePlatformCapabilities();

  // 每项自动任务对这个账号到底跑不跑：卡片的「参与签到」开关读这份结论，
  // 与「账号配置」页共用同一个查询键，改完一处两边同时失效。
  // 功能开关：平台总闸决定组头按钮显不显示，账号开关决定这个号能不能点。
  const gates = useQuery<FeatureGates>({
    queryKey: ['account-feature-gates'],
    queryFn: () => queryCmd('account_feature_gates'),
  });
  const effective = useQuery<Record<string, Record<string, EffectiveTask>>>({
    queryKey: ['account-task-effective'],
    queryFn: () => queryCmd('account_task_effective'),
    staleTime: 30_000,
  });

  // 「添加账号」里每个平台已有几个号：WorkBuddy 国内/国际共用 platform 键，
  // 按 iid 的 @intl 后缀拆开，否则两版会被算成同一个平台。
  const platformCounts = useMemo(() => {
    const out: Record<string, number> = {};
    for (const row of rows) {
      const key =
        row.platform === 'workbuddy' && row.iid.endsWith('@intl')
          ? 'workbuddy_intl'
          : row.platform;
      out[key] = (out[key] ?? 0) + 1;
    }
    return out;
  }, [rows]);

  // 当前子标签记成本机偏好：上次停在「账号配置」，下次进来还停在那儿。
  const [tab, setTab] = usePersistedChoice<CenterTab>('account.center.tab', 'accounts', CENTER_TABS);

  // 四个标签只挂载一次：切走时隐藏而不是卸载，切回来不重新发查询、也不重下 chunk。
  // 渲染期就把当前标签记为已访问，避免切换后先空一帧再补挂载。
  const [visited, setVisited] = useState<Partial<Record<CenterTab, boolean>>>(() => ({
    accounts: true,
    usage: tab === 'usage',
    config: tab === 'config',
    hub: tab === 'hub',
  }));
  if (tab !== 'accounts' && !visited[tab]) {
    setVisited((prev) => ({ ...prev, [tab]: true }));
  }

  // 空闲时预热另外两个标签的查询；悬停/聚焦页签也能补一次。
  // 每个键只预热一次：既不让切换等请求，也不在每次悬停时高频打后端。
  const prefetched = useRef<Set<string>>(new Set());
  const prefetchTabs = useCallback(() => {
    const jobs: Array<[string, () => Promise<unknown>]> = [
      ['hub', () => queryCmd('hub_snapshot')],
      ['config', () => queryCmd('config_get')],
      ['account-task-board', () => queryCmd('account_task_board')],
      ['account-task-effective', () => queryCmd('account_task_effective')],
      ['platform-features', () => queryCmd('platform_features')],
      ['account-feature-gates', () => queryCmd('account_feature_gates')],
    ];
    for (const [key, queryFn] of jobs) {
      if (prefetched.current.has(key)) continue;
      prefetched.current.add(key);
      void qc.prefetchQuery({ queryKey: [key], queryFn, staleTime: 60_000 });
    }
  }, [qc]);
  useEffect(() => {
    const timer = window.setTimeout(prefetchTabs, 400);
    return () => window.clearTimeout(timer);
  }, [prefetchTabs]);

  // 从别处跳过来时带着要看的 iid：挂载后直接选中那一行。
  // 用 sessionStorage 而不是 URL 参数：壳层没有地址栏，页面间传值只活这一次。
  // 详情弹窗挂在账号标签下：停在别的标签时先切回来，否则选中了也看不见。
  useEffect(() => {
    const iid = sessionStorage.getItem('aim.focusAccount');
    if (!iid) return;
    sessionStorage.removeItem('aim.focusAccount');
    setTab('accounts');
    setSelected(iid);
  }, [setTab]);

  // 账号配置页的「添加账号」跳到这里后直接拉开添加弹窗，少点一次。
  useEffect(() => {
    if (sessionStorage.getItem('aim.accountAdd') !== '1') return;
    sessionStorage.removeItem('aim.accountAdd');
    setTab('accounts');
    setAddOpen(true);
  }, [setTab]);

  // 首屏补刷一轮余额（只刷积分，不签到）：每次进账号列表只打一轮平台接口。
  // 并入的另外两个标签不触发——落在它们上面时账号列表还没出场，没有「首屏」可补。
  const creditsLooked = useRef(false);
  useEffect(() => {
    if (creditsLooked.current || tab !== 'accounts' || rows.length === 0) return;
    const iids = rows.filter((r) => r.has_secret && r.enabled).map((r) => r.iid);
    if (iids.length === 0) {
      creditsLooked.current = true;
      return;
    }
    creditsLooked.current = true;
    void runCmd('checkin_credits', { iids, trigger: 'user' }, { onError: () => {} }).then(
      (out) => {
        if (out === undefined) return;
        void qc.invalidateQueries({ queryKey: ['accounts'] });
        void qc.invalidateQueries({ queryKey: ['detail'] });
      },
    );
  }, [rows, qc, tab]);

  // 慢操作的按钮加载态：签到 · 积分 / 切换 / 恢复要等几秒，不给 busy 态看起来就像没点上
  const { busy, run: runBusy } = useBusy();
  // ZCode 账号库自己的动作在途时回传的忙碌键：它改写客户端登录态，整页的锁要一起落下
  const [zcodeBusy, setZcodeBusy] = useState<string | null>(null);
  const lock = busy ?? zcodeBusy;
  // 正在切换的那一行（busy 的 key 形如 switch:<iid>）：光环呼吸，成功后再留一段收尾高光
  const switchingIid = busy?.startsWith('switch:') ? busy.slice('switch:'.length) : null;
  useEffect(() => {
    if (!switchedIid) return;
    const timer = window.setTimeout(() => setSwitchedIid(null), 900);
    return () => window.clearTimeout(timer);
  }, [switchedIid]);

  // 轮换完成后端推 rotation:progress：这里只刷新提示与列表，权威结果仍是按钮的 await 返回
  useEffect(() => {
    let alive = true;
    const un = listen<RotationReport>('rotation:progress', (e) => {
      if (!alive) return;
      toast(rotationSummary(e.payload));
      void qc.invalidateQueries({ queryKey: ['accounts'] });
      void qc.invalidateQueries({ queryKey: ['current'] });
      void qc.invalidateQueries({ queryKey: ['switchable'] });
    });
    return () => {
      alive = false;
      void un.then((fn) => fn()).catch(() => {});
    };
  }, [qc]);

  // ---- 拖动排序：指针逻辑在 use-row-drag，这里只负责持久化 ----
  // 分组与账号共用同一条 account_reorder：前者移动整块，后者移动单个账号。
  const commitOrder = async (iids: string[]) => {
    if ((await runCmd('account_reorder', { iids })) === undefined) return;
    qc.invalidateQueries({ queryKey: ['accounts'] });
  };
  const { dragging, dropAt, startDrag } = useRowDrag(rows, busy, commitOrder);
  const { dragging: groupDragging, dropAt: groupDropAt, startDrag: startGroupDrag } = useGroupDrag(
    rows,
    busy,
    commitOrder,
  );

  /** 键盘上移/下移分组：与拖拽一样整块重排，走同一条 account_reorder。 */
  const moveGroup = async (key: string, delta: number) => {
    if (busy) return;
    const iids = moveGroupBy(rows, key, delta);
    if (!iids) return;
    await commitOrder(iids);
  };

  /** 键盘上移/下移：分组后只在同组内移动，仍走同一条 account_reorder。 */
  const moveRow = async (iid: string, delta: number) => {
    if (busy) return;
    const group = groupAccounts(rows).find((g) => g.rows.some((r) => r.iid === iid));
    if (!group) return;
    const moved = moveBy(
      group.rows.map((r) => r.iid),
      iid,
      delta,
    );
    if (!moved) return;
    const iids = rows.map((r) => r.iid);
    const slots = group.rows.map((r) => r.iid);
    const positions = slots.map((id) => iids.indexOf(id));
    positions.forEach((pos, at) => {
      iids[pos] = moved[at];
    });
    if ((await runCmd('account_reorder', { iids })) === undefined) return;
    qc.invalidateQueries({ queryKey: ['accounts'] });
  };

  // 「签到」：只提交签到，不查余额。后端按本地当日标记去重，已签的不会重复提交。
  const runCheckin = () =>
    runBusy('checkin', async () => {
      const iids = rows.filter((r) => r.has_secret && r.enabled).map((r) => r.iid);
      if (iids.length === 0) {
        toast('没有可签到的账号（先添加账号）');
        return;
      }
      const report = await runCmd('checkin_batch', { iids });
      if (report === undefined) return;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
      ]);
      toast(
        `签到完成：成功 ${report.success} · 已签 ${report.already} · 失败 ${report.failed} · 跳过 ${report.skipped}\n${report.message}`,
      );
    });

  // 「刷新积分」：只查余额与批次，不提交签到。ima 这类平台的签到结论随这一发返回。
  const runRefreshCredits = () =>
    runBusy('credits', async () => {
      const iids = rows.filter((r) => r.has_secret && r.enabled).map((r) => r.iid);
      if (iids.length === 0) {
        toast('没有可刷新的账号（先添加账号）');
        return;
      }
      const report = await runCmd('checkin_credits', { iids, trigger: 'user' });
      if (report === undefined) return;
      // 只有后端标了 error 才算失败：成功但没拿到数值不能标红。
      const errors: Record<string, string> = {};
      for (const [iid, snapshot] of report) {
        if (snapshot.error) errors[iid] = snapshot.error;
      }
      setQueryErrors(errors);
      // 等列表与详情真正重取完再报「完成」：否则 toast 说刷新完了，屏幕还是旧值
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
      ]);
      const failed = Object.keys(errors).length;
      toast(
        `刷新积分完成：${report.length} 个账号${failed > 0 ? ` · 失败 ${failed}` : ''}${
          failed > 0 ? '\n失败原因见列表红字与「日志 → 执行动作」' : ''
        }`,
      );
    });

  // 刷新凭据：重扫客户端，把每个账号的最新凭据、到期时间写回本地库，
  // 并同步登录态。余额不在这一步查（那是「刷新积分」按钮）。
  // 顶部全量入口与平台行分组入口共用这条链路。
  const refreshCredentials = (iids: string[], busyKey: string) =>
    runBusy(busyKey, async () => {
      if (iids.length === 0) {
        toast('没有可刷新的账号');
        return;
      }
      const report = await runCmd('account_refresh_credentials', { iids });
      if (report === undefined) return;
      const parts = [
        report.refreshed > 0 ? `更新 ${report.refreshed}` : '',
        report.up_to_date > 0 ? `已是最新 ${report.up_to_date}` : '',
        report.need_reauth > 0 ? `需重新授权 ${report.need_reauth}` : '',
        report.unsupported > 0 ? `不支持 ${report.unsupported}` : '',
        report.failed > 0 ? `失败 ${report.failed}` : '',
      ].filter(Boolean);
      const head = `刷新凭据完成：${report.total} 个账号 · ${parts.join(' · ') || '无需处理'} · ${fmtMs(report.ms)}`;
      toast(
        report.errors.length === 0
          ? head
          : `${head}\n${report.errors.slice(0, 2).join('\n')}${
              report.errors.length > 2 ? `\n…另 ${report.errors.length - 2} 条见日志` : ''
            }`,
      );
      // 重扫也会更新登录态与可切换范围：一起重取，别等下一次进页面
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
        qc.invalidateQueries({ queryKey: ['current'] }),
        qc.invalidateQueries({ queryKey: ['switchable'] }),
        qc.invalidateQueries({ queryKey: ['codebuddy-targets'] }),
      ]);
    });

  const batchRefreshCredentials = () =>
    refreshCredentials(
      rows.map((r) => r.iid),
      'refresh-credentials',
    );

  // 批量轮换是全局动作：逐个切号 → 等续期 → 重扫写回，会关客户端并改写登录态。
  // 它不复用 groupFlow（那是单账号弹窗队列），确认统一走 confirmAction。
  const runRotation = () => {
    void (async () => {
      const ok = await confirmAction({
        title: '批量轮换凭据',
        message:
          '会对每个可切换账号依次切换 → 等待续期 → 重扫写回凭据。\n' +
          '过程中会依次关闭并重开客户端、改写登录态；不支持切换的账号会跳过；结束后尝试切回原来的账号。\n' +
          '请先保存客户端里未提交的工作，再开始。',
        danger: true,
        okText: '开始轮换',
      });
      if (!ok) return;
      await runBusy('rotation', async () => {
        const preview = await runCmd('account_rotation_preview');
        if (preview === undefined) return;
        const iids = preview.switchable.map(([iid]) => iid);
        if (iids.length === 0) {
          toast(`没有可切换的账号，已跳过${preview.reason ? `：${preview.reason}` : ''}`);
          return;
        }
        const report = await runCmd('account_rotation_run', { iids, restore: true });
        if (report === undefined) return;
        toast(rotationSummary(report));
        // 切号会改写登录态与可切换范围，列表与详情一起重取，不等下次进页面
        await Promise.all([
          qc.invalidateQueries({ queryKey: ['accounts'] }),
          qc.invalidateQueries({ queryKey: ['current'] }),
          qc.invalidateQueries({ queryKey: ['switchable'] }),
          qc.invalidateQueries({ queryKey: ['detail'] }),
        ]);
      });
    })();
  };

  // 平台行的重扫：只对这一组启用的账号执行，停用的号不跟着重扫。
  const groupRefreshCredentials = (group: AccountGroup) =>
    refreshCredentials(
      group.rows.filter((r) => r.enabled).map((r) => r.iid),
      `group-renew:${group.key}`,
    );

  // 平台级刷新全部额度：入口只开在 WorkBuddy 两版的组头（口径见 platform-presentation.ts）。
  // 逐账号的读数由后端探测完经 quota:refreshed 推送，列表已在监听，这里不逐个再拉。
  const groupRefreshQuota = (group: AccountGroup) =>
    runBusy(`group-quota:${group.key}`, async () => {
      const report = await runCmd('model_free_quota_refresh_all', {
        edition: group.key === 'workbuddy_intl' ? 'intl' : 'cn',
      });
      if (report === undefined || !report.message) return;
      toast(report.message);
    });

  // 添加账号的整条链路（关客户端 → 备份登录态 → 打开登录页 → 扫描）都在弹窗里，
  // 页面只负责在扫完后刷新列表——弹窗中途不关，用户才看得到「正在做什么」。
  const afterAddScanned = () => {
    qc.invalidateQueries({ queryKey: ['accounts'] });
    qc.invalidateQueries({ queryKey: ['current'] });
    qc.invalidateQueries({ queryKey: ['switchable'] });
    qc.invalidateQueries({ queryKey: ['facets'] });
    qc.invalidateQueries({ queryKey: ['sessions'] });
  };

  // ---- 操作列 ----
  /** 恢复/切换只改了客户端库；本地会话索引要重扫一次才会换成新账号名。 */
  const rescanSessions = () => {
    queryCmd('session_scan').catch(() => {});
  };

  const doSwitch = () => {
    const target = switchTarget;
    if (!target) return;
    setSwitchTarget(null);
    void runBusy(`switch:${target.iid}`, async () => {
      try {
        const r = await queryCmd('account_switch', { iid: target.iid });
        setSwitchedIid(target.iid);
        toast(r.message);
        // 切换会改写客户端登录态，也会把旧账号的会话关联过来：列表、当前账号、会话页都要刷
        qc.invalidateQueries({ queryKey: ['current'] });
        qc.invalidateQueries({ queryKey: ['switchable'] });
        qc.invalidateQueries({ queryKey: ['accounts'] });
        qc.invalidateQueries({ queryKey: ['detail'] });
        qc.invalidateQueries({ queryKey: ['sessions'] });
        qc.invalidateQueries({ queryKey: ['facets'] });
        if (target.platform === 'workbuddy') rescanSessions();
      } catch (e) {
        // 切换失败代价高，kind 给界面机会说清下一步（client_running = 客户端没能自动关掉）
        const kind = errKind(e);
        toast(
          kind === 'client_running'
            ? `客户端没能自动关闭，请从托盘退出后再试。\n${errText(e)}`
            : errText(e),
        );
      }
    });
  };

  const doRestore = () => {
    const target = restoreTarget;
    if (!target) return;
    setRestoreTarget(null);
    void runBusy(`restore:${target.iid}`, async () => {
      try {
        const r = await queryCmd('account_restore_sessions', { iid: target.iid });
        toast(
          r.changed_rows > 0
            ? `已把 ${r.changed_rows} 条历史会话关联到「${target.name}」`
            : '没有需要关联的会话（当前账号已经能看到全部历史）',
        );
        qc.invalidateQueries({ queryKey: ['sessions'] });
        qc.invalidateQueries({ queryKey: ['facets'] });
        rescanSessions();
      } catch (e) {
        const kind = errKind(e);
        toast(kind === 'client_running' ? `请先关闭 WorkBuddy 再恢复会话。\n${errText(e)}` : errText(e));
      }
    });
  };

  const toggleEnabled = (row: AccountView) =>
    runBusy(`enabled:${row.iid}`, async () => {
      const changed = await runCmd('account_set_enabled', {
        iid: row.iid,
        enabled: !row.enabled,
      });
      if (changed === undefined) return;
      toast(`已${row.enabled ? '停用' : '启用'}「${row.name}」`);
      qc.invalidateQueries({ queryKey: ['accounts'] });
    });

  const removeAccount = async (row: AccountView) => {
    // 不可逆动作（同页的会话归档 / 彻底删除都有确认）
    if (
      !(await confirmAction({
        title: `移除账号「${row.name}」？`,
        message: '只删本机记录，客户端登录态不动。',
        danger: true,
      }))
    )
      return;
    if ((await runCmd('account_delete', { iid: row.iid })) === undefined) return;
    toast('已从账号库移除（客户端登录态未动）');
    if (selected === row.iid) setSelected(null);
    qc.invalidateQueries({ queryKey: ['accounts'] });
  };

  const canSwitchAccount = (row: AccountView) =>
    features.on(featurePlatform(row.platform, row.iid), FEATURE_SWITCH);
  const canRestoreAccount = (row: AccountView) =>
    features.on(featurePlatform(row.platform, row.iid), FEATURE_RESTORE);
  const canSwitchIde = (row: AccountView) =>
    features.on(featurePlatform(row.platform, row.iid), FEATURE_SWITCH_IDE);
  const canSwitchIdea = (row: AccountView) =>
    features.on(featurePlatform(row.platform, row.iid), FEATURE_SWITCH_IDEA);

  // ---- 平台行操作：单账号命令共用一条逐号队列 ----

  const startGroupFlow = (rows: AccountView[]) => {
    const targets = rows.filter((row) => row.enabled);
    if (targets.length === 0) {
      toast('这一组没有可操作的启用账号');
      return;
    }
    flowDone.current = false;
    setGroupFlow({ rows: targets });
  };

  const advanceFlow = () => {
    void qc.invalidateQueries({ queryKey: ['accounts'] });
    void qc.invalidateQueries({ queryKey: ['detail'] });
    void qc.invalidateQueries({ queryKey: ['current'] });
    void qc.invalidateQueries({ queryKey: ['switchable'] });
    // 成功回调之后弹窗还会调一次 onClose，标记一下别把它当成用户取消
    flowDone.current = true;
    setGroupFlow((flow) =>
      flow && flow.rows.length > 1 ? { ...flow, rows: flow.rows.slice(1) } : null,
    );
  };

  const closeFlow = () => {
    if (flowDone.current) {
      flowDone.current = false;
      return;
    }
    setGroupFlow(null);
  };

  // ZCode 账号库自己改了库（保存登录 / 添加 / 切换 / 删除）：账号列表由它那边失效，
  // 这里补上「当前登录」「可切换」两份——它们不随账号列表一起重取
  const zcodeAccountsChanged = () => {
    void qc.invalidateQueries({ queryKey: ['current'] });
    void qc.invalidateQueries({ queryKey: ['switchable'] });
  };

  // 参与 / 退出自动签到：只改这一个账号的 checkin 开关，别的任务开关原样保留。
  const toggleCheckin = (row: AccountView) =>
    runBusy(`checkin-flag:${row.iid}`, async () => {
      const flags = await queryCmd('account_task_flags', { iid: row.iid });
      const current = effective.data?.[row.iid]?.checkin?.enabled ?? false;
      if ((await runCmd('account_task_flags_set', {
        iid: row.iid,
        flags: { ...flags, checkin: !current },
      })) === undefined)
        return;
      qc.invalidateQueries({ queryKey: ['account-task-effective'] });
      qc.invalidateQueries({ queryKey: ['account-task-board'] });
      toast(!current ? `「${row.name}」已参与自动签到` : `「${row.name}」已退出自动签到`);
    });

  // 三端同号、分开切换：这两个动作只动 CodeBuddy IDE / 插件的登录，
  // 用这个账号的 WorkBuddy 档案写入（卡片的「切换登录」只切 WorkBuddy 本体）。
  const switchCodebuddy = (row: AccountView, target: 'software' | 'idea') =>
    runBusy(`switch-${target}:${row.iid}`, async () => {
      const label = target === 'software' ? 'CodeBuddy IDE' : 'CodeBuddy 插件';
      const ok = await confirmAction({
        title: `切换 ${label} 登录`,
        message:
          `把 ${label} 的登录切成国内版账号「${row.name}」？\n\n` +
          `用这个账号的 WorkBuddy 档案写入，写前自动备份；需要先关闭 ${label}。\n` +
          '切换后会清掉该端的账号缓存，模型与权限按新账号重新拉取。',
      });
      if (!ok) return;
      const r = await runCmd('account_switch_codebuddy', { iid: row.iid, target });
      if (r === undefined) return;
      toast(r.message);
      qc.invalidateQueries({ queryKey: ['codebuddy-targets'] });
    });

  // 列表的入参只拼一次：账号库一条都没有时，页面在「还没有账号」下面仍要渲染 ZCode 账号库的空分组，
  // 它的「添加账号 / 保存登录」只在那里的工具条里
  const listProps: AccountListProps = {
    rows,
    selected,
    onSelect: setSelected,
    currentSet,
    switchableSet,
    canJudgeSwitch: current.isSuccess && switchable.isSuccess,
    featureOn: features.on,
    capability: capabilities.available,
    canSwitch: canSwitchAccount,
    canRestore: canRestoreAccount,
    canSwitchIde,
    canSwitchIdea,
    effective: effective.data,
    featureGates: gates.data,
    queryErrors,
    busyKey: lock,
    onBusyChange: setZcodeBusy,
    switchingIid,
    switchedIid,
    dragging,
    dropAt,
    startDrag,
    moveRow: (iid, delta) => void moveRow(iid, delta),
    groupDragging,
    groupDropAt,
    startGroupDrag,
    moveGroup: (key, delta) => void moveGroup(key, delta),
    handlers: {
      onSwitch: setSwitchTarget,
      onSwitchIde: (row) => void switchCodebuddy(row, 'software'),
      onSwitchIdea: (row) => void switchCodebuddy(row, 'idea'),
      onRestore: setRestoreTarget,
      onToggleEnabled: (row) => void toggleEnabled(row),
      onDelete: (row) => void removeAccount(row),
      onToggleCheckin: (row) => void toggleCheckin(row),
      onGroupRenew: (group) => void groupRefreshCredentials(group),
      onGroupQuota: (group) => void groupRefreshQuota(group),
      // 重新授权只针对点中的这个账号，复用同一条单账号弹窗队列
      onReauth: (row) => startGroupFlow([row]),
    },
    onAccountsChanged: zcodeAccountsChanged,
    loading: accounts.isLoading,
  };
  const theme = useThemeChoice();
  const Skin = getAccountLayout(theme);

  return (
    <>
      <div className="flex flex-col gap-4">
        {/* 悬停 / 键盘聚焦页签就预热：真正点下去时请求多半已经在路上或已缓存 */}
        <div onMouseEnter={prefetchTabs} onFocusCapture={prefetchTabs}>
          <Tabs
            label="账号中心视图"
            size="md"
            variant="solid"
            className="self-start"
            value={tab}
            onValueChange={(next) => setTab(next as CenterTab)}
            items={[
              { value: 'accounts', label: '账号' },
              { value: 'usage', label: '用量' },
              { value: 'config', label: '账号配置' },
              { value: 'hub', label: '技能与 MCP' },
            ]}
          />
        </div>
        <div className="flex flex-col gap-4" style={{ display: tab === 'accounts' ? 'flex' : 'none' }}>
            <Skin
              slots={{
                header: (
                  <div className="flex flex-wrap items-center justify-end gap-3">
                    <AccountToolbar
                      busy={lock}
                      platforms={Object.keys(platformCounts)}
                      onAdd={() => setAddOpen(true)}
                      onCheckin={runCheckin}
                      onRefreshCredits={runRefreshCredits}
                      onRefreshCredentials={batchRefreshCredentials}
                      onRotation={runRotation}
                    />
                  </div>
                ),
                content: (
                  <div className="flex min-w-0 flex-col gap-4">
                    {accounts.isError ? (
                      <div className="rounded-xl bg-card shadow-card">
                        <StateBlock
                          kind="error"
                          title="读账号失败"
                          detail={errText(accounts.error)}
                          onRetry={() => accounts.refetch()}
                        />
                      </div>
                    ) : !accounts.isLoading && rows.length === 0 ? (
                      <>
                        <div className="rounded-xl bg-card shadow-card">
                          <StateBlock
                            kind="empty"
                            title="还没有账号"
                            detail="启动时默认扫描客户端（可在设置里关掉）；也可以点「添加账号」登录后入库。"
                          />
                        </div>
                        {/* 一条账号都没有时也留着 ZCode 账号库的入口：它的「添加国内版 / 添加国际版 / 保存登录」只在那里的工具条里 */}
                        <AccountList {...listProps} rows={[]} loading={false} />
                      </>
                    ) : (
                      <AccountList {...listProps} />
                    )}
                  </div>
                ),
              }}
            />
        </div>
        {visited.usage && (
          <div className="flex flex-col gap-4" style={{ display: tab === 'usage' ? 'flex' : 'none' }}>
            <Suspense fallback={<TabChunkLoading />}>
              <UsagePage />
            </Suspense>
          </div>
        )}
        {visited.config && (
          <div className="flex flex-col gap-4" style={{ display: tab === 'config' ? 'flex' : 'none' }}>
            <Suspense fallback={<TabChunkLoading />}>
              <AccountConfigPage />
            </Suspense>
          </div>
        )}
        {visited.hub && (
          <div className="flex flex-col gap-4" style={{ display: tab === 'hub' ? 'flex' : 'none' }}>
            <Suspense fallback={<TabChunkLoading />}>
              <HubPage />
            </Suspense>
          </div>
        )}
      </div>

      {/* 详情：点昵称即开，不跳页、不占列表滚动 */}
      {selectedRow && (
        <AccountDetailDialog
          key={selectedRow.iid}
          account={selectedRow}
          isCurrent={currentSet.has(selectedRow.iid)}
          error={queryErrors[selectedRow.iid]}
          onClose={() => setSelected(null)}
        />
      )}

      <AddAccountDialog
        open={addOpen}
        counts={platformCounts}
        onClose={() => setAddOpen(false)}
        onScanned={afterAddScanned}
      />

      <SwitchDialog
        target={switchTarget}
        // 没有登录态档案的账号（网页登录）也让他点开：弹窗里写明为什么切不了、怎么补
        switchable={switchTarget ? switchableSet.has(switchTarget.iid) : true}
        busy={busy?.startsWith('switch:') ?? false}
        onClose={() => setSwitchTarget(null)}
        onConfirm={doSwitch}
      />

      <RestoreDialog
        target={restoreTarget}
        busy={busy?.startsWith('restore:') ?? false}
        onClose={() => setRestoreTarget(null)}
        onConfirm={doRestore}
      />

      {/* 平台行操作的弹窗：队列里当前账号，成功后自动推进下一个 */}
      <ReauthDialog
        target={groupFlow ? flowRow : null}
        onClose={closeFlow}
        onDone={advanceFlow}
      />
    </>
  );
}
