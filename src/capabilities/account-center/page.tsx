// 账号中心：四个模块的容器（账号 / 技能 MCP / 会话 / 接口反代）。
//
// 这一层只做两件事：
//   1. 备齐三个槽位（工具条 / 内容 / 模块入口），数据口径与查询键保持原样；
//   2. 按当前主题从 skins 注册表取骨架，页面不写死区块顺序。
//
// 其余三个模块的页面原样嵌入（懒加载），不改它们的信息结构——迁移的是入口，不是功能。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { Suspense, lazy, useEffect, useMemo, useRef, useState } from 'react';
import { errKind, errText } from '@/lib/ipc';
import { StateBlock } from '@/components/ui/form';
import { toast } from '@/components/ui/toast';
import { fmtMs } from '@/lib/format';
import {
  FEATURE_RESTORE,
  FEATURE_SWITCH,
  featurePlatform,
  usePlatformFeatures,
} from '@/lib/features';
import type { AccountView } from '@/lib/types';
import { ACCOUNT_MODULES, ModuleDock, type ModuleKey } from './dock';
import { AccountDetailDialog } from './detail';
import { RestoreDialog, SwitchDialog } from './actions';
import { AccountList } from './list';
import { AddAccountDialog, AccountToolbar } from './toolbar';
import { moveBy, useRowDrag } from './use-row-drag';
import { moveGroupBy, useGroupDrag } from './use-group-drag';
import { groupAccounts } from './platform-presentation';
import { getAccountLayout } from '@/app/skins/registry';
import { useThemeChoice } from '@/lib/theme';

/** 嵌入的模块按需加载：不打开就不会下载它们的 chunk。 */
const HostedHub = lazy(() => import('@/capabilities/hub/page'));
const HostedSessions = lazy(() => import('@/capabilities/sessions/page'));
const HostedModelApi = lazy(() => import('@/capabilities/model-api/page'));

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

  // 模块默认落在「账号」；从别处（命令面板 / 会话快搜）跳进来时带 aim.focusModule
  const [module, setModule] = useState<ModuleKey>(() => {
    const wanted = sessionStorage.getItem('aim.focusModule');
    sessionStorage.removeItem('aim.focusModule');
    return ACCOUNT_MODULES.some((m) => m.id === wanted) ? (wanted as ModuleKey) : 'accounts';
  });

  // 壳层把「go('sessions')」改道到本页时只发事件：已经在本页时不必重挂组件
  useEffect(() => {
    const onModule = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      // 事件与 sessionStorage 是同一件事的两条路径：已经在本页时只走事件，
      // 留下那个键会让下次重新挂载时莫名其妙跳到别的模块，所以在这里顺手清掉
      sessionStorage.removeItem('aim.focusModule');
      if (ACCOUNT_MODULES.some((m) => m.id === id)) setModule(id as ModuleKey);
    };
    window.addEventListener('aim:module', onModule);
    return () => window.removeEventListener('aim:module', onModule);
  }, []);

  const [selected, setSelected] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [switchTarget, setSwitchTarget] = useState<AccountView | null>(null);
  const [restoreTarget, setRestoreTarget] = useState<AccountView | null>(null);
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

  // 从别处跳过来时带着要看的 iid：挂载后直接选中那一行，并切回账号模块。
  // 用 sessionStorage 而不是 URL 参数：壳层没有地址栏，页面间传值只活这一次。
  useEffect(() => {
    const iid = sessionStorage.getItem('aim.focusAccount');
    if (!iid) return;
    sessionStorage.removeItem('aim.focusAccount');
    setModule('accounts');
    setSelected(iid);
  }, []);

  // 每次进入「账号」模块补刷一轮余额（只刷积分，不签到）。停在其他模块时不打平台接口：
  // 用户点进来不是要看余额，多打一轮只是白白消耗请求。
  const creditsLooked = useRef(false);
  useEffect(() => {
    if (module !== 'accounts' || creditsLooked.current || rows.length === 0) return;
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
  }, [rows, qc, module]);

  // 慢操作的按钮加载态：签到 · 积分 / 切换 / 恢复要等几秒，不给 busy 态看起来就像没点上
  const { busy, run: runBusy } = useBusy();
  // 正在切换的那一行（busy 的 key 形如 switch:<iid>）：光环呼吸，成功后再留一段收尾高光
  const switchingIid = busy?.startsWith('switch:') ? busy.slice('switch:'.length) : null;
  useEffect(() => {
    if (!switchedIid) return;
    const timer = window.setTimeout(() => setSwitchedIid(null), 900);
    return () => window.clearTimeout(timer);
  }, [switchedIid]);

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

  // 「签到 · 积分」：一个入口走完两件事。后端先刷余额（ima 这类平台的签到结论
  // 也在这一发里落地），再对今天还没签的账号签到；已签的只刷积分，不重复提交。
  const refreshAndCheckin = () =>
    runBusy('round', async () => {
      const iids = rows.filter((r) => r.has_secret && r.enabled).map((r) => r.iid);
      if (iids.length === 0) {
        toast('没有可刷新的账号（先添加账号）');
        return;
      }
      const report = await runCmd('checkin_refresh', { iids });
      if (report === undefined) return;

      // 只有后端标了 error 才算失败：成功但没拿到数值不能标红。
      const errors: Record<string, string> = {};
      for (const row of report.credits) {
        if (row.snapshot.error) errors[row.iid] = row.snapshot.error;
      }
      setQueryErrors(errors);
      // 等列表与详情真正重取完再报「完成」：否则 toast 说刷新完了，屏幕还是旧值
      await Promise.all([
        qc.invalidateQueries({ queryKey: ['accounts'] }),
        qc.invalidateQueries({ queryKey: ['detail'] }),
      ]);
      const creditFailed = Object.keys(errors).length;
      const parts = [
        report.signed > 0 ? `新签 ${report.signed}` : '',
        report.already > 0 ? `已签 ${report.already}` : '',
        report.not_applicable > 0 ? `无签到 ${report.not_applicable}` : '',
        report.deferred > 0 ? `延后 ${report.deferred}` : '',
        report.checkin_failed > 0 ? `签到失败 ${report.checkin_failed}` : '',
        creditFailed > 0 ? `积分失败 ${creditFailed}` : '',
      ].filter(Boolean);
      const head = `签到 · 积分完成：${report.total} 个账号 · ${parts.join(' · ') || '无需处理'} · ${fmtMs(report.ms)}`;
      toast(
        creditFailed === 0 && report.checkin_failed === 0
          ? head
          : `${head}
失败原因见列表红字与「日志 → 执行动作」`,
      );
    });

  // 批量刷新凭据：重扫客户端，把每个账号的最新凭据、到期时间写回本地库，
  // 并同步登录态。余额不在这一步查（那是「签到 · 积分」按钮）。
  const batchRefreshCredentials = () =>
    runBusy('refresh-credentials', async () => {
      const iids = rows.map((r) => r.iid);
      if (iids.length === 0) {
        toast('还没有账号');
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
        title: '确认操作',
        message: `从账号库移除「${row.name}」？\n只删本机记录，客户端登录态不动。`,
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

  const theme = useThemeChoice();
  const Skin = getAccountLayout(theme);

  return (
    <>
      <Skin
        slots={{
          header:
            module === 'accounts' ? (
              <div className="flex flex-wrap items-center justify-end gap-3">
                <AccountToolbar
                  busy={busy}
                  onAdd={() => setAddOpen(true)}
                  onRefreshAndCheckin={refreshAndCheckin}
                  onRefreshCredentials={batchRefreshCredentials}
                />
              </div>
            ) : null,
          content:
            module === 'accounts' ? (
              <div id="module-panel-accounts" role="tabpanel" className="flex min-w-0 flex-col gap-4">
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
                  <div className="rounded-xl bg-card shadow-card">
                    <StateBlock
                      kind="empty"
                      title="还没有账号"
                      detail="启动时默认扫描客户端（可在设置里关掉）；也可以点「添加账号」登录后入库。"
                    />
                  </div>
                ) : (
                  <AccountList
                    rows={rows}
                    selected={selected}
                    onSelect={setSelected}
                    currentSet={currentSet}
                    switchableSet={switchableSet}
                    canJudgeSwitch={current.isSuccess && switchable.isSuccess}
                    featureOn={features.on}
                    canSwitch={canSwitchAccount}
                    canRestore={canRestoreAccount}
                    queryErrors={queryErrors}
                    busy={!!busy}
                    switchingIid={switchingIid}
                    switchedIid={switchedIid}
                    dragging={dragging}
                    dropAt={dropAt}
                    startDrag={startDrag}
                    moveRow={(iid, delta) => void moveRow(iid, delta)}
                    groupDragging={groupDragging}
                    groupDropAt={groupDropAt}
                    startGroupDrag={startGroupDrag}
                    moveGroup={(key, delta) => void moveGroup(key, delta)}
                    onSwitch={setSwitchTarget}
                    onRestore={setRestoreTarget}
                    onToggleEnabled={(row) => void toggleEnabled(row)}
                    onDelete={(row) => void removeAccount(row)}
                    loading={accounts.isLoading}
                  />
                )}
              </div>
            ) : (
              <div id={`module-panel-${module}`} role="tabpanel" className="min-w-0">
                <Suspense
                  fallback={
                    <div className="h-64 skeleton-block rounded-xl bg-card shadow-card" aria-busy="true" />
                  }
                >
                  {module === 'hub' && <HostedHub />}
                  {module === 'sessions' && <HostedSessions />}
                  {module === 'model-api' && <HostedModelApi />}
                </Suspense>
              </div>
            ),
          moduleNav: <ModuleDock value={module} onChange={setModule} />,
        }}
      />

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
    </>
  );
}
