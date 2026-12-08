// 技能与 MCP 分发：一页两个视图（技能 / MCP），都以卡片网格展示分发库条目。
// 链接导入 / 手动导入进库，部署写本机所有目标；不再展示「软件自带」区块。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { PaneCard, ItemCard, ItemGrid, PlatformTags, reportText } from './parts';
import { ManualSkillDialog } from './manual-import';
import { SkillUrlDialog, McpUrlDialog, McpLocalDialog } from './url-import';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useState } from 'react';
import { errText } from '@/lib/ipc';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { SkeletonRows, StateBlock, Textarea } from '@/components/ui/form';
import { Checkbox, Hint, Notice, Tabs, Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import type { HubSnapshot, SkillRow } from '@/lib/types';

export default function HubPage() {
  const qc = useQueryClient();
  const hub = useQuery<HubSnapshot>({
    queryKey: ['hub'],
    queryFn: () => queryCmd('hub_snapshot'),
    // 扫各软件技能目录本身就慢；本地目录不会秒变，另有 hub:changed 事件主动失效。
    staleTime: 60_000,
  });

  // 技能 / MCP 两个视图；会话管理已彻底移除
  const [pane, setPane] = useState<'skills' | 'mcp'>('skills');
  const [deployName, setDeployName] = useState<string | null>(null);
  const [selectedSkills, setSelectedSkills] = useState<Set<string>>(new Set());
  const [onlyStale, setOnlyStale] = useState(false);
  const [manualOpen, setManualOpen] = useState(false);
  const [skillUrlOpen, setSkillUrlOpen] = useState(false);
  const [mcpUrlOpen, setMcpUrlOpen] = useState(false);
  const [mcpLocalOpen, setMcpLocalOpen] = useState(false);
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
  // 待迁移筛选给冲突提示一个就地出口：看到提示就能收窄到那几条，不用自己逐卡找。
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
  const allVisibleSelected = visibleSkills.length > 0 && visibleSkills.every((s) => selectedSkills.has(s.name));

  const toggleSkill = (name: string, checked: boolean) =>
    setSelectedSkills((prev) => {
      const next = new Set(prev);
      if (checked) next.add(name);
      else next.delete(name);
      return next;
    });

  const toggleAllVisible = (checked: boolean) =>
    setSelectedSkills((prev) => {
      const next = new Set(prev);
      for (const skill of visibleSkills) {
        if (checked) next.add(skill.name);
        else next.delete(skill.name);
      }
      return next;
    });

  const deployedTags = (skill: SkillRow) => ({
    synced: skill.states.filter(([, state]) => state === 'synced').map(([key]) => labelOf(key)),
    stale: skill.states.filter(([, state]) => state === 'stale').map(([key]) => labelOf(key)),
  });

  const deploy = () =>
    runBusy('deploy', async () => {
      const name = deployName!;
      const report = await runCmd('hub_skill_deploy', { name, targets: allKeys });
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

  // 一键部署全部：names 取当前视图内的条目（技能视图跟随「只看待迁移」筛选），
  // targets 仍写本机全部目标；单条部署入口与对话框保持原样。
  const deployAllSkills = (names: string[]) =>
    runBusy('deploy-all', async () => {
      const report = await runCmd('hub_skill_deploy_many', { names, targets: allKeys });
      if (report === undefined) return;
      // 单条失败不中断整批：按 steps.ok 汇总，失败原因由 reportText 逐条带出。
      const failed = report.steps.filter((s) => !s.ok).length;
      toast(
        failed > 0
          ? `${report.steps.length - failed} 项成功，${failed} 项失败\n${reportText(report.steps)}`
          : reportText(report.steps) || '没有可写的软件',
      );
      refresh();
    });

  const deployAllMcp = (names: string[]) =>
    runBusy('mcp-deploy-all', async () => {
      const report = await runCmd('hub_mcp_deploy_many', { names, targets: mcpKeys });
      if (report === undefined) return;
      const failed = report.steps.filter((s) => !s.ok).length;
      toast(
        failed > 0
          ? `${report.steps.length - failed} 项成功，${failed} 项失败\n${reportText(report.steps)}`
          : reportText(report.steps) || '没有可写的软件',
      );
      refresh();
    });

  /** 批量部署确认话术一处维护：全部条目写到本机所有软件，旧副本先备份进回收站。 */
  const askDeployAll = (kind: 'skill' | 'mcp', count: number) =>
    confirmAction({
      title: kind === 'skill' ? '一键部署全部技能' : '一键部署全部 MCP',
      message: `把分发库里全部 ${count} 项${kind === 'skill' ? '技能' : 'MCP'}部署到本机所有软件，已有的旧副本会先备份进回收站。`,
      okText: '开始部署',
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
          : `从所有软件删除 MCP「${name}」？各平台配置会先备份进回收站。`,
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
          onValueChange={(v) => setPane(v as 'skills' | 'mcp')}
          items={[
            { value: 'skills', label: `技能 ${snap.skills.length}` },
            { value: 'mcp', label: `MCP ${mcpLibrary.length}` },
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

          <div className="flex flex-wrap justify-end gap-2">
            <Button
              variant="primary"
              loading={busy === 'deploy-all'}
              disabled={visibleSkills.length === 0 || !!busy}
              onClick={async () => {
                const names = visibleSkills.map((s) => s.name);
                if (names.length === 0) return;
                if (!(await askDeployAll('skill', names.length))) return;
                void deployAllSkills(names);
              }}
            >
              一键部署全部技能
            </Button>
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
            <Button variant="soft" disabled={!!busy} onClick={() => setSkillUrlOpen(true)}>
              链接导入技能
            </Button>
            <Button variant="primary" onClick={() => setManualOpen(true)}>
              手动导入技能
            </Button>
          </div>

          <PaneCard
            title="分发清单"
            hint={`${snap.skills.length} 个技能 · 已引用 ${syncedCount} · 待迁移 ${conflicts.length} · 部署写入所有软件`}
            actions={
              visibleSkills.length > 0 ? (
                <label className="flex cursor-pointer items-center gap-1.5 text-xs text-fg2">
                  <Checkbox
                    checked={allVisibleSelected}
                    aria-label={onlyStale ? '全选当前显示的待迁移技能' : '全选当前分发清单'}
                    onChange={(event) => toggleAllVisible(event.target.checked)}
                  />
                  全选
                </label>
              ) : undefined
            }
          >
            {visibleSkills.length === 0 ? (
              <StateBlock
                kind="empty"
                title="分发库还是空的"
                detail="用链接导入或手动导入把自己准备的技能放进分发库，之后就能部署到各软件。"
                action={
                  <div className="flex flex-wrap items-center justify-center gap-2">
                    <Button size="sm" variant="soft" disabled={!!busy} onClick={() => setSkillUrlOpen(true)}>
                      链接导入技能
                    </Button>
                    <Button size="sm" variant="soft" onClick={() => setManualOpen(true)}>
                      手动导入技能
                    </Button>
                  </div>
                }
              />
            ) : (
              <ItemGrid>
                {visibleSkills.map((skill) => {
                  const tags = deployedTags(skill);
                  return (
                    <ItemCard
                      key={skill.name}
                      head={
                        <>
                          <Checkbox
                            checked={selectedSkills.has(skill.name)}
                            aria-label={`选择「${skill.name}」`}
                            onChange={(event) => toggleSkill(skill.name, event.target.checked)}
                            className="mt-1"
                          />
                          <div className="min-w-0 flex-1">
                            <p className="truncate text-sm font-semibold text-fg" title={skill.name}>
                              {skill.name}
                            </p>
                            {!skill.valid && (
                              <Tag tone="bad" className="mt-1.5 rounded-full px-2">
                                {skill.reason}
                              </Tag>
                            )}
                          </div>
                        </>
                      }
                      body={
                        <>
                          <Hint content={skill.description || '没有说明'} focusable={false}>
                            <p
                              className="line-clamp-2 min-h-[40px] text-xs leading-5 text-muted"
                              title={skill.description || '没有说明'}
                            >
                              {skill.description || '没有说明'}
                            </p>
                          </Hint>
                          <div className="mt-3">
                            <PlatformTags synced={tags.synced} stale={tags.stale} />
                          </div>
                        </>
                      }
                      foot={
                        <>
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
                        </>
                      }
                    />
                  );
                })}
              </ItemGrid>
            )}
          </PaneCard>
        </>
      )}

      {pane === 'mcp' && (
        <>
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              variant="primary"
              loading={busy === 'mcp-deploy-all'}
              disabled={mcpLibrary.length === 0 || !!busy}
              onClick={async () => {
                if (!(await askDeployAll('mcp', mcpLibrary.length))) return;
                void deployAllMcp(mcpLibrary.map((m) => m.name));
              }}
            >
              一键部署全部 MCP
            </Button>
            <Button variant="soft" disabled={!!busy} onClick={() => setMcpLocalOpen(true)}>
              本地文件导入 MCP
            </Button>
            <Button variant="soft" disabled={!!busy} onClick={() => setMcpUrlOpen(true)}>
              链接导入 MCP
            </Button>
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
            {mcpLibrary.length === 0 ? (
              <StateBlock
                kind="empty"
                title="分发库里还没有 MCP 条目"
                detail="用本地文件、链接导入或粘贴一份配置建条目，之后就能部署到各软件。"
                action={
                  <div className="flex flex-wrap items-center justify-center gap-2">
                    <Button size="sm" variant="soft" disabled={!!busy} onClick={() => setMcpLocalOpen(true)}>
                      本地文件导入 MCP
                    </Button>
                    <Button size="sm" variant="soft" disabled={!!busy} onClick={() => setMcpUrlOpen(true)}>
                      链接导入 MCP
                    </Button>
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
                  </div>
                }
              />
            ) : (
              <ItemGrid>
                {mcpLibrary.map((row) => (
                  <ItemCard
                    key={row.name}
                    head={
                      <>
                        <div className="min-w-0 flex-1">
                          <p className="truncate text-sm font-semibold text-fg" title={row.name}>
                            {row.name}
                          </p>
                        </div>
                        <Tag tone={row.disabled ? 'warn' : 'ok'} className="shrink-0 rounded-full px-2">
                          {row.disabled ? '停用' : '启用'}
                        </Tag>
                      </>
                    }
                    body={
                      <>
                        <p className="break-all font-mono text-xs leading-5 text-muted" title={row.command}>
                          {row.command || '没有命令'}
                        </p>
                        <div className="mt-3">
                          <PlatformTags synced={row.targets.map(labelOf)} />
                        </div>
                      </>
                    }
                    foot={
                      <>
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
                      </>
                    }
                  />
                ))}
              </ItemGrid>
            )}
          </PaneCard>
        </>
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
      <SkillUrlDialog open={skillUrlOpen} onClose={() => setSkillUrlOpen(false)} />
      <McpUrlDialog open={mcpUrlOpen} onClose={() => setMcpUrlOpen(false)} targets={mcpKeys} />
      <McpLocalDialog open={mcpLocalOpen} onClose={() => setMcpLocalOpen(false)} targets={mcpKeys} />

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
