// 技能与 MCP 分发：一页两个视图（技能 / MCP）。分发写本机所有目标，不再选平台；
// 每个视图底部按软件分组列出「软件自带」条目，可逐条或整组收录。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { SourceTag } from './parts';
import { ManualSkillDialog } from './manual-import';
import { SessionStoragePane } from './storage';
import { SessionListPage } from '@/capabilities/sessions/list';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useState, type ReactNode } from 'react';
import { errText } from '@/lib/ipc';
import { fmtSize } from '@/lib/format';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { SkeletonRows, StateBlock } from '@/components/ui/form';
import { DataTable } from '@/components/ui/table';
import { Hint, Notice, Tabs, Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import type { HubSnapshot, Step } from '@/lib/types';

function reportText(steps: Step[]): string {
  return steps
    .map((s) => `${s.target}：${s.message}${s.conflict ? '（冲突，未覆盖）' : ''}`)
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
      <span className={`inline-block ${max} truncate align-bottom`}>{text}</span>
    </Hint>
  );
}

/** 一个分区卡片：标题 + 一句话定位 + 右侧动作。两个视图共用。 */
function PaneCard({
  title,
  hint,
  actions,
  children,
}: {
  title: ReactNode;
  hint?: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="overflow-hidden rounded-[20px] border border-line bg-card shadow-card">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-line bg-bg/60 px-4 py-3">
        <div className="flex min-w-0 flex-wrap items-baseline gap-x-3 gap-y-1">
          <h2 className="text-md font-semibold text-fg">{title}</h2>
          {hint && <span className="text-xs text-muted">{hint}</span>}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
      <div className="overflow-x-auto">{children}</div>
    </div>
  );
}

export default function HubPage() {
  const qc = useQueryClient();
  const hub = useQuery<HubSnapshot>({
    queryKey: ['hub'],
    queryFn: () => queryCmd('hub_snapshot'),
  });

  // 技能 / MCP / 会话三个视图：会话已并入本页，不再占独立导航位
  const [pane, setPane] = useState<'skills' | 'mcp' | 'sessions'>('skills');
  const [deployName, setDeployName] = useState<string | null>(null);
  const [manualOpen, setManualOpen] = useState(false);
  const [mcpOpen, setMcpOpen] = useState(false);
  const [mcpText, setMcpText] = useState('');
  const [mcpDeployName, setMcpDeployName] = useState<string | null>(null);
  const { busy, run: runBusy } = useBusy();

  const refresh = () => qc.invalidateQueries({ queryKey: ['hub'] });

  if (hub.isLoading) {
    return (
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
  if (hub.isError) {
    return (
      <StateBlock
        kind="error"
        title="读技能库失败"
        detail={errText(hub.error)}
        onRetry={() => hub.refetch()}
      />
    );
  }

  const snap = hub.data!;
  // 分发目标固定为本机识别出的全部软件；MCP 只写有本地配置文件的那些。
  const allKeys = snap.targets.map((t) => t.key);
  const mcpKeys = snap.targets.filter((t) => t.mcp_file).map((t) => t.key);
  const labelOf = (key: string) => snap.targets.find((t) => t.key === key)?.label ?? key;
  const conflicts = snap.skills.filter((s) => s.states.some(([, state]) => state === 'stale'));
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

  const deploy = (overwrite: boolean) =>
    runBusy('deploy', async () => {
      const name = deployName!;
      const report = await runCmd('hub_skill_deploy', {
        name,
        targets: allKeys,
        overwrite,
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
      okText: '删除',
    });

  return (
    <div className="stagger flex flex-col gap-4">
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

      {pane === 'skills' && (
        <>
          {conflicts.length > 0 && (
            <Notice tone="warn" className="rounded-2xl px-4 py-2.5 text-xs">
              {conflicts.length} 个技能副本与库不一致，下次启动时会自动同步。
            </Notice>
          )}

          <div className="flex justify-end">
            <Button variant="primary" onClick={() => setManualOpen(true)}>
              手动导入技能
            </Button>
          </div>

          <PaneCard
            title="分发清单"
            hint={`${snap.skills.length} 个技能 · 部署即写入本机所有软件`}
          >
            <DataTable
              dense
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
              className="text-md [&_th]:py-2 [&_td]:py-2"
              rows={snap.skills}
              rowKey={(skill) => skill.name}
              empty={
                <StateBlock
                  kind="empty"
                  title="分发库还是空的"
                  detail="手动导入自己准备的技能，或从下方软件自带技能里收录。"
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
                    dense
                    className="text-md [&_th]:py-2 [&_td]:py-2"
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
            hint={`${mcpLibrary.length} 条 · 部署即写入所有支持本地配置的软件`}
          >
            <DataTable
              dense
              className="text-md [&_th]:py-2 [&_td]:py-2"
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
                  detail="点「手动导入 MCP」粘贴一份配置，或从下方软件自带条目里收录。"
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
                    dense
                    className="text-md [&_th]:py-2 [&_td]:py-2"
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
              onClick={() => deploy(false)}
            >
              部署到所有软件
            </Button>
            <Button
              variant="danger"
              disabled={!!busy}
              loading={busy === 'deploy'}
              onClick={() => deploy(true)}
            >
              强制覆盖
            </Button>
          </>
        }
      >
        <p className="text-sm text-muted">
          已有同名但内容不同的副本会报冲突并跳过，不会静默覆盖；确认要替换时才用「强制覆盖」。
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
        <p className="mb-2 text-xs text-muted">
          支持常见配置格式，写入前会自动备份原文件。
        </p>
        <textarea
          className="h-40 w-full rounded-2xl border border-line bg-bg/60 p-3 font-mono text-xs"
          value={mcpText}
          onChange={(e) => setMcpText(e.target.value)}
          placeholder='{"mcpServers": {"github": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"]}}}'
        />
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
