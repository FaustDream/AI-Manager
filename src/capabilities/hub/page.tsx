// 技能与 MCP 分发：一页两个视图（技能 / MCP）。分发写本机所有目标，不再选平台；
// 每个视图底部按软件分组列出「软件自带」条目，可逐条或整组收录。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { PaneCard, SourceTag, hubListDensity } from './parts';
import { ManualSkillDialog } from './manual-import';
import { SessionStoragePane } from './storage';
import { SessionListPage } from '@/capabilities/sessions/list';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useState } from 'react';
import { errText } from '@/lib/ipc';
import { fmtSize } from '@/lib/format';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { SkeletonRows, StateBlock, Textarea } from '@/components/ui/form';
import { DataTable } from '@/components/ui/table';
import { Checkbox, Hint, Notice, Tabs, Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import type { HubSnapshot, Step } from '@/lib/types';

function reportText(steps: Step[]): string {
  // conflict 只由 MCP 写入产生：平台已有同名、但非本工具写入的条目时拒绝覆盖。
  // 技能部署不再报冲突——旧副本先备份进回收站再换成指向分发库的链接。
  return steps
    .map((s) => `${s.target}：${s.message}${s.conflict ? '（同名条目非本工具写入，未覆盖）' : ''}`)
    .join('\n');
}

/**
 * 单元格内的单行截断片段。
 *
 * 不直接给 `td` 加 `max-w-*`：在 `table-layout: auto` 下浏览器**忽略单元格的
 * max-width**，内容照样把列撑宽或折行。限宽必须落在内层元素上，省略号才生效。
 */
function Clip({ text, max }: { text: string; max: string }) {
  return (
    <Hint content={text} focusable={false}>
      {/* title 是读屏/键盘的兜底：气泡走悬停，读屏读得到完整值，都不额外增加 tab 停靠点 */}
      <span title={text} className={`inline-block ${max} truncate align-bottom`}>{text}</span>
    </Hint>
  );
}

/** 分发状态：只列真正落了副本的平台，数量给用户扫，名字留给需要核对时看。 */
function DeployStates({
  states,
  labelOf,
}: {
  states: Array<[string, string]>;
  labelOf: (key: string) => string;
}) {
  const synced = states.filter(([, state]) => state === 'synced').map(([key]) => labelOf(key));
  const stale = states.filter(([, state]) => state === 'stale').map(([key]) => labelOf(key));
  if (synced.length === 0 && stale.length === 0) {
    return <Tag tone="muted" variant="outline">未部署</Tag>;
  }
  return (
    <div className="flex flex-wrap items-center gap-1">
      {synced.length > 0 && (
        // 平台名是核对用的完整值：让提示可聚焦，键盘也能读到，不只靠悬停
        <Hint content={synced.join('、')}>
          <Tag tone="ok" variant="outline">已引用 {synced.length}</Tag>
        </Hint>
      )}
      {stale.length > 0 && (
        <Hint content={stale.join('、')}>
          <Tag tone="warn" variant="outline">待迁移 {stale.length}</Tag>
        </Hint>
      )}
    </div>
  );
}

export default function HubPage() {
  const qc = useQueryClient();
  const hub = useQuery<HubSnapshot>({
    queryKey: ['hub'],
    queryFn: () => queryCmd('hub_snapshot'),
    // 扫各软件技能目录本身就慢；本地目录不会秒变，另有 hub:changed 事件主动失效。
    staleTime: 60_000,
  });

  // 技能 / MCP / 会话三个视图：会话已并入本页，不再占独立导航位
  const [pane, setPane] = useState<'skills' | 'mcp' | 'sessions'>('skills');
  const [deployName, setDeployName] = useState<string | null>(null);
  const [selectedSkills, setSelectedSkills] = useState<Set<string>>(new Set());
  const [onlyStale, setOnlyStale] = useState(false);
  const [manualOpen, setManualOpen] = useState(false);
  const [mcpOpen, setMcpOpen] = useState(false);
  const [mcpText, setMcpText] = useState('');
  const [mcpDeployName, setMcpDeployName] = useState<string | null>(null);
  const { busy, run: runBusy } = useBusy();

  const refresh = () => qc.invalidateQueries({ queryKey: ['hub'] });

  // 首屏（确实没有快照）才给整页骨架；有快照时后台重取照常显示内容，
  // 只在页签旁给一条轻提示——切回来不该再经历一次「正在读取各软件的技能目录」。
  if (!hub.data) {
    return hub.isError ? (
      <StateBlock
        kind="error"
        title="读技能库失败"
        detail={errText(hub.error)}
        onRetry={() => hub.refetch()}
      />
    ) : (
      <div className="flex flex-col gap-4" aria-busy="true">
        <div className="skeleton-in h-9 w-48 rounded-full bg-hover" />
        <p className="skeleton-in text-xs text-muted">正在读取各软件的技能目录…</p>
        <div className="overflow-hidden rounded-[20px] border border-line bg-card p-4 shadow-card">
          <div className="mb-2 h-4 w-28 skeleton-block rounded bg-hover" />
          <table className="w-full border-collapse">
            <tbody>
              <SkeletonRows rows={5} cols={4} />
            </tbody>
          </table>
        </div>
      </div>
    );
  }

  const snap = hub.data;
  // 分发目标固定为本机识别出的全部软件；MCP 只写有本地配置文件的那些。
  const allKeys = snap.targets.map((t) => t.key);
  const mcpKeys = snap.targets.filter((t) => t.mcp_file).map((t) => t.key);
  const labelOf = (key: string) => snap.targets.find((t) => t.key === key)?.label ?? key;
  const conflicts = snap.skills.filter((s) => s.states.some(([, state]) => state === 'stale'));
  // 待迁移筛选给冲突提示一个就地出口：看到提示就能收窄到那几条，不用自己逐行找。
  const staleNames = new Set(conflicts.map((s) => s.name));
  const syncedCount = snap.skills.filter((s) =>
    s.states.some(([, state]) => state === 'synced'),
  ).length;
  const visibleSkills =
    onlyStale && staleNames.size > 0
      ? snap.skills.filter((s) => staleNames.has(s.name))
      : snap.skills;
  // 删除名单只取当前视图内的勾选项：按钮计数、确认文案、实际删除共用这一个来源，
  // 筛选态下视图外的勾选项保留在状态里，但不参与本次删除，避免误删。
  const selectedNames = visibleSkills
    .filter((skill) => selectedSkills.has(skill.name))
    .map((skill) => skill.name);
  const mcpLibrary = snap.mcp.filter((m) => m.targets.length > 0);
  const builtinSkillGroups = snap.targets
    .map((target) => ({
      target,
      rows: target.installed.filter((skill) => !skill.in_library),
    }))
    .filter((group) => group.rows.length > 0);
  const builtinMcpGroups = snap.targets
    .filter((target) => !!target.mcp_file)
    .map((target) => ({
      target,
      rows: snap.mcp.filter(
        (row) => row.present.includes(target.key) && !row.targets.includes(target.key),
      ),
    }))
    .filter((group) => group.rows.length > 0);

  const deploy = () =>
    runBusy('deploy', async () => {
      const name = deployName!;
      const report = await runCmd('hub_skill_deploy', {
        name,
        targets: allKeys,
      });
      if (report === undefined) return;
      toast(reportText(report.steps) || '没有可写的软件');
      setDeployName(null);
      refresh();
    });

  const importMcp = () =>
    runBusy('mcp', async () => {
      if (!mcpText.trim()) return;
      const r = await runCmd('hub_mcp_import', { text: mcpText, targets: mcpKeys });
      if (r === undefined) return;
      toast(`写入 ${r.names.join('、')}\n${reportText(r.report.steps)}`);
      setMcpOpen(false);
      setMcpText('');
      refresh();
    });

  const deployMcp = () =>
    runBusy('mcp-deploy', async () => {
      const name = mcpDeployName!;
      const report = await runCmd('hub_mcp_deploy', { name, targets: mcpKeys });
      if (report === undefined) return;
      toast(reportText(report.steps) || '没有可写的软件');
      setMcpDeployName(null);
      refresh();
    });

  const takeSkill = (name: string, key: string) =>
    runBusy(`take:${name}:${key}`, async () => {
      const info = await runCmd('hub_skill_import', { target: key, name });
      if (info === undefined) return;
      toast(`已收录进分发库：${info.name}`);
      refresh();
    });

  const takeAllSkills = (names: string[], key: string) =>
    runBusy(`take-all:${key}`, async () => {
      const report = await runCmd('hub_skill_import_many', { target: key, names });
      if (report === undefined) return;
      toast(
        report.errors.length
          ? `收录 ${report.imported.length} 个，${report.errors.length} 个失败：${report.errors[0]}`
          : `已收录进分发库：${report.imported.join('、')}`,
      );
      refresh();
    });

  const claimMcp = (name: string, source: string) =>
    runBusy(`mcp-claim:${name}:${source}`, async () => {
      const report = await runCmd('hub_mcp_claim', {
        name,
        source,
        targets: mcpKeys,
      });
      if (report === undefined) return;
      toast(reportText(report.steps) || '已收录进分发库');
      refresh();
    });

  const deleteSkill = (name: string) =>
    runBusy(`delete:${name}`, async () => {
      const report = await runCmd('hub_skill_delete', { name });
      if (report === undefined) return;
      toast(reportText(report.steps) || '已删除');
      refresh();
    });

  const deleteSkills = (names: string[]) =>
    runBusy(`delete-many:${names.length}`, async () => {
      const report = await runCmd('hub_skill_delete_many', { names });
      if (report === undefined) return;
      const failed = report.steps.filter((step) => !step.ok);
      toast(
        failed.length === 0
          ? `已删除 ${names.length} 个技能`
          : `${names.length} 个技能的删除中有 ${failed.length} 条失败：${failed[0].target}：${failed[0].message}`,
      );
      // 只清掉本次真正删掉的；筛选态下视图外的勾选项留着，切回全部时不会被悄悄清空
      setSelectedSkills((prev) => {
        const next = new Set(prev);
        for (const name of names) next.delete(name);
        return next;
      });
      refresh();
    });

  const deleteMcp = (name: string) =>
    runBusy(`mcp-delete:${name}`, async () => {
      const report = await runCmd('hub_mcp_delete', { name });
      if (report === undefined) return;
      toast(reportText(report.steps) || '已删除');
      refresh();
    });

  /** 统一删除的确认话术一处维护：库和所有平台一起删、备份进回收站。 */
  const askDelete = (kind: 'skill' | 'mcp', name: string) =>
    confirmAction({
      title: kind === 'skill' ? '统一删除技能' : '统一删除 MCP',
      message:
        kind === 'skill'
          ? `从分发库和本机所有软件删除「${name}」？各平台副本和库中副本都会先备份进回收站，之后不会再自动同步回来。`
          : `从所有软件删除 MCP「${name}」？包括软件自带的同名条目；各平台配置会先备份进回收站。`,
      danger: true,
      okText: kind === 'skill' ? '删除技能' : '删除 MCP',
    });

  /** 批量确认沿用单条口径：库和所有平台一起删、每份先备份进回收站。 */
  const askDeleteSkills = (names: string[]) =>
    confirmAction({
      title: `批量删除 ${names.length} 个技能`,
      message: `从分发库和本机所有软件删除这 ${names.length} 个技能（${names.slice(0, 5).join('、')}${names.length > 5 ? ' 等' : ''}）？库和各平台副本都会先备份进回收站，之后不会再自动同步回来；回收站里可以恢复。`,
      danger: true,
      okText: `删除这 ${names.length} 个技能`,
    });

  return (
    <div className="stagger flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <Tabs
          label="分发视图"
          size="md"
          variant="solid"
          value={pane}
          className="self-start"
          onValueChange={(v) => setPane(v as 'skills' | 'mcp' | 'sessions')}
          items={[
            { value: 'skills', label: `技能 ${snap.skills.length}` },
            { value: 'mcp', label: `MCP ${mcpLibrary.length}` },
            { value: 'sessions', label: '会话' },
          ]}
        />
        {hub.isFetching && (
          <span className="inline-flex items-center gap-1.5 text-xs text-muted" role="status" aria-live="polite">
            <span className="skeleton-in h-1 w-10 animate-pulse rounded-full bg-line-strong" aria-hidden />
            刷新中
          </span>
        )}
      </div>

      {pane === 'skills' && (
        <>
          {conflicts.length > 0 && (
            <Notice tone="warn" className="rounded-2xl px-4 py-3 text-sm">
              <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
                <span>
                  {conflicts.length} 个技能仍是旧副本：启动同步会换成指向分发库的链接，旧副本先备份进回收站。
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  aria-pressed={onlyStale}
                  onClick={() => setOnlyStale((v) => !v)}
                >
                  {onlyStale ? '显示全部技能' : `只看这 ${conflicts.length} 个`}
                </Button>
              </div>
            </Notice>
          )}

          <div className="flex justify-end gap-2">
            {selectedNames.length > 0 && (
              <Button
                variant="danger"
                disabled={!!busy}
                onClick={async () => {
                  if (!(await askDeleteSkills(selectedNames))) return;
                  void deleteSkills(selectedNames);
                }}
              >
                删除所选 {selectedNames.length} 个技能
              </Button>
            )}
            <Button variant="primary" onClick={() => setManualOpen(true)}>
              手动导入技能
            </Button>
          </div>

          <PaneCard
            title="分发清单"
            hint={`${snap.skills.length} 个技能 · 已引用 ${syncedCount} · 待迁移 ${conflicts.length} · 部署写入所有软件`}
          >
            <DataTable
              className={`text-md ${hubListDensity}`}
              lead={{
                width: 32,
                head: (
                  <Checkbox
                    checked={visibleSkills.length > 0 && visibleSkills.every((s) => selectedSkills.has(s.name))}
                    aria-label={onlyStale ? '全选当前显示的待迁移技能' : '全选当前分发清单'}
                    onChange={(event) =>
                      setSelectedSkills((prev) => {
                        const next = new Set(prev);
                        for (const skill of visibleSkills) {
                          if (event.target.checked) next.add(skill.name);
                          else next.delete(skill.name);
                        }
                        return next;
                      })
                    }
                  />
                ),
                cell: (skill) => (
                  <Checkbox
                    checked={selectedSkills.has(skill.name)}
                    aria-label={`选择「${skill.name}」`}
                    onChange={(event) =>
                      setSelectedSkills((prev) => {
                        const next = new Set(prev);
                        if (event.target.checked) next.add(skill.name);
                        else next.delete(skill.name);
                        return next;
                      })
                    }
                  />
                ),
              }}
              columns={[
                {
                  key: 'name',
                  header: '技能',
                  cell: (skill) => (
                    <>
                      <Clip text={skill.name} max="max-w-[220px]" />
                      {!skill.valid && <Tag tone="bad" className="rounded-full px-2">{skill.reason}</Tag>}
                    </>
                  ),
                },
                {
                  key: 'origin',
                  header: '来源',
                  width: 128,
                  cell: (skill) => (
                    <SourceTag
                      kind={skill.origin === 'official' ? 'official' : 'manual'}
                      from={skill.origin_target}
                      label={labelOf}
                    />
                  ),
                },
                {
                  key: 'deployed',
                  header: '部署',
                  width: 112,
                  cell: (skill) => <DeployStates states={skill.states} labelOf={labelOf} />,
                },
                {
                  key: 'desc',
                  header: '说明',
                  className: 'text-xs text-muted',
                  cell: (skill) => <Clip text={skill.description} max="max-w-[360px]" />,
                },
                {
                  key: 'size',
                  header: '大小',
                  width: 80,
                  className: 'text-xs tabular-nums text-muted',
                  cell: (skill) => fmtSize(skill.size),
                },
                {
                  key: 'ops',
                  header: '操作',
                  width: 152,
                  cell: (skill) => (
                    <div className="flex items-center gap-2">
                      <Button size="sm" onClick={() => setDeployName(skill.name)}>
                        部署
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        loading={busy === `delete:${skill.name}`}
                        disabled={!!busy}
                        onClick={async () => {
                          if (!(await askDelete('skill', skill.name))) return;
                          void deleteSkill(skill.name);
                        }}
                      >
                        删除
                      </Button>
                    </div>
                  ),
                },
              ]}
              rows={visibleSkills}
              rowKey={(skill) => skill.name}
              empty={
                <StateBlock
                  kind="empty"
                  title="分发库还是空的"
                  detail="手动导入自己准备的技能，或从下方软件自带技能里收录。"
                  action={
                    <Button size="sm" variant="soft" onClick={() => setManualOpen(true)}>
                      手动导入技能
                    </Button>
                  }
                />
              }
              rowClassName={() => 'group hover:bg-hover'}
            />
          </PaneCard>

          <PaneCard
            title="软件自带技能"
            hint={`${builtinSkillGroups.reduce((n, g) => n + g.rows.length, 0)} 个 · 按软件分组，收录后进分发清单`}
          >
            {builtinSkillGroups.length === 0 ? (
              <StateBlock
                kind="empty"
                title="没有发现软件自带技能"
                detail="各软件的技能目录里没有分发库之外的技能。"
              />
            ) : (
              builtinSkillGroups.map(({ target, rows }) => (
                <div key={target.key} className="border-b border-line last:border-b-0">
                  <div className="flex flex-wrap items-center justify-between gap-2 bg-bg/60 px-4 py-2">
                    <div className="flex items-baseline gap-2">
                      <h3 className="text-sm font-semibold text-fg">{target.label}</h3>
                      <span className="text-xs text-muted">{rows.length} 个</span>
                    </div>
                    <Button
                      size="sm"
                      variant="ghost"
                      loading={busy === `take-all:${target.key}`}
                      disabled={!!busy}
                      onClick={() => void takeAllSkills(rows.map((s) => s.name), target.key)}
                    >
                      全部收录
                    </Button>
                  </div>
                  <DataTable
                    className={`text-md ${hubListDensity}`}
                    columns={[
                      {
                        key: 'name',
                        header: '技能',
                        cell: (inst) => (
                          <>
                            <Clip text={inst.name} max="max-w-[320px]" />
                            {inst.description && (
                              <Hint content={inst.description} focusable={false} className="block max-w-[420px] truncate text-xs text-muted">
                                {inst.description}
                              </Hint>
                            )}
                          </>
                        ),
                      },
                      { key: 'origin', header: '来源', width: 96, cell: () => <SourceTag kind="builtin" /> },
                      {
                        key: 'ops',
                        header: '操作',
                        width: 168,
                        cell: (inst) => (
                          <div className="flex items-center gap-2">
                            <Button
                              size="sm"
                              variant="ghost"
                              loading={busy === `take:${inst.name}:${target.key}`}
                              disabled={!!busy}
                              onClick={() => void takeSkill(inst.name, target.key)}
                            >
                              收录
                            </Button>
                            <Button
                              size="sm"
                              variant="ghost"
                              loading={busy === `delete:${inst.name}`}
                              disabled={!!busy}
                              onClick={async () => {
                                if (!(await askDelete('skill', inst.name))) return;
                                void deleteSkill(inst.name);
                              }}
                            >
                              删除
                            </Button>
                          </div>
                        ),
                      },
                    ]}
                    rows={rows}
                    rowKey={(inst) => inst.name}
                    rowClassName={() => 'hover:bg-hover'}
                  />
                </div>
              ))
            )}
          </PaneCard>
        </>
      )}

      {pane === 'mcp' && (
        <>
          <div className="flex justify-end">
            <Button
              variant="primary"
              onClick={() => {
                setMcpText('');
                setMcpOpen(true);
              }}
            >
              手动导入 MCP
            </Button>
          </div>

          <PaneCard
            title="条目清单"
            hint={`${mcpLibrary.length} 条 · 停用 ${mcpLibrary.filter((m) => m.disabled).length} · 部署写入所有支持的软件`}
          >
            <DataTable
              className={`text-md ${hubListDensity}`}
              columns={[
                {
                  key: 'name',
                  header: '名称',
                  cell: (row) => <Clip text={row.name} max="max-w-[200px]" />,
                },
                {
                  key: 'command',
                  header: '命令',
                  className: 'font-mono text-xs text-muted',
                  cell: (row) => <Clip text={row.command} max="max-w-[360px]" />,
                },
                {
                  key: 'state',
                  header: '状态',
                  width: 96,
                  cell: (row) => <Tag tone={row.disabled ? 'warn' : 'ok'} className="rounded-full px-2">{row.disabled ? '停用' : '启用'}</Tag>,
                },
                {
                  key: 'ops',
                  header: '操作',
                  width: 152,
                  cell: (row) => (
                    <div className="flex items-center gap-2">
                      <Button size="sm" onClick={() => setMcpDeployName(row.name)}>
                        部署
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        loading={busy === `mcp-delete:${row.name}`}
                        disabled={!!busy}
                        onClick={async () => {
                          if (!(await askDelete('mcp', row.name))) return;
                          void deleteMcp(row.name);
                        }}
                      >
                        删除
                      </Button>
                    </div>
                  ),
                },
              ]}
              rows={mcpLibrary}
              rowKey={(row) => row.name}
              empty={
                <StateBlock
                  kind="empty"
                  title="分发库里还没有 MCP 条目"
                  detail="粘贴一份配置建条目，或从下方软件自带条目里收录。"
                  action={
                    <Button
                      size="sm"
                      variant="soft"
                      onClick={() => {
                        setMcpText('');
                        setMcpOpen(true);
                      }}
                    >
                      手动导入 MCP
                    </Button>
                  }
                />
              }
              rowClassName={() => 'hover:bg-hover'}
            />
          </PaneCard>

          <PaneCard
            title="软件自带 MCP"
            hint={`${builtinMcpGroups.reduce((n, g) => n + g.rows.length, 0)} 条 · 按软件分组，收录后进分发清单`}
          >
            {builtinMcpGroups.length === 0 ? (
              <StateBlock
                kind="empty"
                title="没有发现软件自带 MCP 条目"
                detail="各软件的本地配置里没有分发库之外的条目。"
              />
            ) : (
              builtinMcpGroups.map(({ target, rows }) => (
                <div key={target.key} className="border-b border-line last:border-b-0">
                  <div className="flex flex-wrap items-center justify-between gap-2 bg-bg/60 px-4 py-2">
                    <div className="flex items-baseline gap-2">
                      <h3 className="text-sm font-semibold text-fg">{target.label}</h3>
                      <span className="text-xs text-muted">{rows.length} 条</span>
                    </div>
                  </div>
                  <DataTable
                    className={`text-md ${hubListDensity}`}
                    columns={[
                      {
                        key: 'name',
                        header: '名称',
                        cell: (row) => (
                          <>
                            <Clip text={row.name} max="max-w-[200px]" />
                            <span className="ml-2 inline-block align-middle">
                              <SourceTag kind="builtin" />
                            </span>
                          </>
                        ),
                      },
                      {
                        key: 'command',
                        header: '命令',
                        className: 'font-mono text-xs text-muted',
                        cell: (row) => <Clip text={row.command} max="max-w-[360px]" />,
                      },
                      {
                        key: 'state',
                        header: '状态',
                        width: 80,
                        cell: (row) => <Tag tone={row.disabled ? 'warn' : 'ok'} className="rounded-full px-2">{row.disabled ? '停用' : '启用'}</Tag>,
                      },
                      {
                        key: 'ops',
                        header: '操作',
                        width: 168,
                        cell: (row) => (
                          <div className="flex items-center gap-2">
                            <Button
                              size="sm"
                              variant="ghost"
                              loading={busy === `mcp-claim:${row.name}:${target.key}`}
                              disabled={!!busy}
                              onClick={async () => {
                                if (
                                  !(await confirmAction({
                                    title: '收录 MCP',
                                    message: `收录「${row.name}」并写入所有支持本地配置的软件？原配置会补上归属标记，同名冲突不会覆盖。`,
                                    okText: '收录',
                                  }))
                                ) return;
                                void claimMcp(row.name, target.key);
                              }}
                            >
                              收录
                            </Button>
                            <Button
                              size="sm"
                              variant="ghost"
                              loading={busy === `mcp-delete:${row.name}`}
                              disabled={!!busy}
                              onClick={async () => {
                                if (!(await askDelete('mcp', row.name))) return;
                                void deleteMcp(row.name);
                              }}
                            >
                              删除
                            </Button>
                          </div>
                        ),
                      },
                    ]}
                    rows={rows}
                    rowKey={(row) => row.name}
                    rowClassName={() => 'hover:bg-hover'}
                  />
                </div>
              ))
            )}
          </PaneCard>
        </>
      )}

      {pane === 'sessions' && (
        <div className="flex flex-col gap-4">
          <SessionListPage embedded />
          <SessionStoragePane />
        </div>
      )}

      <Dialog
        open={deployName !== null}
        title={`部署「${deployName ?? ''}」`}
        subtitle="写入本机支持的所有软件，不需要选择平台"
        onClose={() => setDeployName(null)}
        footer={
          <>
            <Button onClick={() => setDeployName(null)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              disabled={!!busy}
              loading={busy === 'deploy'}
              onClick={() => deploy()}
            >
              部署到所有软件
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          平台已有的同名目录会先备份进回收站，再换成指向分发库的链接。
        </p>
      </Dialog>

      <ManualSkillDialog open={manualOpen} onClose={() => setManualOpen(false)} />

      <Dialog
        open={mcpOpen}
        title="手动导入 MCP"
        subtitle="粘贴一份 MCP 配置，写入所有支持本地配置的软件"
        onClose={() => setMcpOpen(false)}
        wide
        footer={
          <>
            <Button onClick={() => setMcpOpen(false)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              onClick={importMcp}
              disabled={!mcpText.trim() || !!busy}
              loading={busy === 'mcp'}
            >
              写入所有软件
            </Button>
          </>
        }
      >
        <p className="mb-3 text-xs text-muted">
          支持常见配置格式，写入前会自动备份原文件。
        </p>
        <label className="flex flex-col gap-1.5" htmlFor="mcp-config-text">
          <span className="text-xs font-medium text-fg2">MCP 配置内容</span>
          <Textarea
            id="mcp-config-text"
            className="h-40 font-mono text-xs"
            value={mcpText}
            onChange={(e) => setMcpText(e.target.value)}
            placeholder='{"mcpServers": {"github": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"]}}}'
          />
        </label>
      </Dialog>

      <Dialog
        open={mcpDeployName !== null}
        title={`部署「${mcpDeployName ?? ''}」`}
        subtitle="写入所有支持本地配置的软件，不需要选择平台"
        onClose={() => setMcpDeployName(null)}
        footer={
          <>
            <Button onClick={() => setMcpDeployName(null)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              disabled={!!busy}
              loading={busy === 'mcp-deploy'}
              onClick={deployMcp}
            >
              部署到所有软件
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          内容从已有该条目的软件读回，遇到同名冲突会提示，不会静默覆盖。
        </p>
      </Dialog>
    </div>
  );
}
