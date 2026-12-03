// 技能与 MCP 分发：分发中心（分发库 → 各软件）、软件分组（个人 + 自带）、手动导入。
//
// 两条硬规则：
//   · 「分发中心」是**分发入口**，不是全部技能的汇总——各软件自带的技能只在
//     对应软件标签页里成组展示，不做跨软件汇总列表；
//   · 个人技能与官方（自带 / 收录来的）技能不混在一个无标识的列表里：
//     每条都带来源标签，软件分组里还分成两个分区。
// 冲突不静默覆盖：deploy 需要 overwrite 确认，后端已兜底，前端给「覆盖」入口。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { SubTabs, SourceTag, TargetPicker } from './parts';
import { ImportDialog } from './import-dialog';
import { ManualSkillDialog } from './manual-import';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { useState, type ReactNode } from 'react';
import { errText } from '@/lib/ipc';
import { fmtSize } from '@/lib/format';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { SkeletonRows, StateBlock } from '@/components/ui/form';
import { DataTable } from '@/components/ui/table';
import { Hint, Notice, Tabs, Tag, Tooltip } from '@/components/ui';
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

// 状态矩阵列头的平台代码：3 字符内，与点阵共用同一网格严格对齐（悬停有全称）
const CODE: Record<string, string> = {
  qoder_cn: 'QCN',
  qoder_intl: 'QIN',
  trae_cn: 'TCN',
  trae_intl: 'TIN',
  workbuddy_cn: 'WCN',
  workbuddy_intl: 'WIN',
  codebuddy: 'CB',
  zcode: 'ZC',
  doubao: 'DB',
};

const STATE_LABEL: Record<string, string> = { synced: '最新', stale: '待更新', missing: '未部署' };

/** 一个分区卡片：标题 + 一句话定位 + 右侧动作。分发中心与软件分组共用。 */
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
    // 表格页：分区头保持紧凑但留足呼吸；表体自带边界所以不再套内边距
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

/** 子标签（技能 / MCP）：与顶部主标签同款式，但更小一档。 */
export default function HubPage() {
  const qc = useQueryClient();
  const hub = useQuery<HubSnapshot>({
    queryKey: ['hub'],
    queryFn: () => queryCmd('hub_snapshot'),
  });

  const [deployName, setDeployName] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  // 视图标签：'distribute' = 分发中心（分发库 + 全部 MCP），其余为平台 key
  const [tab, setTab] = useState<string>('distribute');
  // 每个视图里再分技能 / MCP 两个子页
  const [pane, setPane] = useState<'skills' | 'mcp'>('skills');
  // 对话框动作（部署/移除/写 MCP）的加载态
  const { busy, run: runBusy } = useBusy();
  const [importPick, setImportPick] = useState(false);
  const [manualOpen, setManualOpen] = useState(false);
  const [mcpOpen, setMcpOpen] = useState(false);
  const [mcpText, setMcpText] = useState('');
  const [mcpTargets, setMcpTargets] = useState<Set<string>>(new Set());
  // MCP 行「部署」对话框：把已有条目写到更多平台
  const [mcpDeployName, setMcpDeployName] = useState<string | null>(null);
  const [mcpPicked, setMcpPicked] = useState<Set<string>>(new Set());
  // 收录软件自带的 MCP：来源平台固定，其余平台由用户挑
  const [claim, setClaim] = useState<{ name: string; source: string } | null>(null);
  const [claimPicked, setClaimPicked] = useState<Set<string>>(new Set());

  const toggle = (set: Set<string>, key: string, apply: (s: Set<string>) => void) => {
    const next = new Set(set);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    apply(next);
  };

  const refresh = () => qc.invalidateQueries({ queryKey: ['hub'] });

  const deploy = (overwrite: boolean) =>
    runBusy('deploy', async () => {
      const name = deployName!;

      const report = await runCmd('hub_skill_deploy', {
        name,
        targets: [...picked],
        overwrite,
      });

      if (report === undefined) return;
      toast(reportText(report.steps) || '没有选择平台');
      setDeployName(null);
      refresh();
    });

  const importMcp = () =>
    runBusy('mcp', async () => {
      if (!mcpText.trim() || mcpTargets.size === 0) return;

      const r = await runCmd('hub_mcp_import', {
        text: mcpText,
        targets: [...mcpTargets],
      });

      if (r === undefined) return;
      toast(`写入 ${r.names.join('、')}\n${reportText(r.report.steps)}`);
      setMcpOpen(false);
      setMcpText('');
      refresh();
    });

  const removeMcp = (name: string, keys: string[]) =>
    runBusy(`mcp-remove:${name}`, async () => {
      const report = await runCmd('hub_mcp_remove', { name, targets: keys });

      if (report === undefined) return;
      toast(reportText(report.steps) || '先在右侧勾选平台');
      refresh();
    });

  // 把一条已存在的 MCP 条目写到更多平台（源条目由后端从所在平台读回）
  const deployMcp = () =>
    runBusy('mcp-deploy', async () => {
      const name = mcpDeployName!;

      const report = await runCmd('hub_mcp_deploy', {
        name,
        targets: [...mcpPicked],
      });

      if (report === undefined) return;
      toast(reportText(report.steps) || '没有选择平台');
      setMcpDeployName(null);
      refresh();
    });

  // 收录一条软件自带的 MCP：后端在原平台补标记，再写到勾选的平台
  const claimMcp = () =>
    runBusy('mcp-claim', async () => {
      if (!claim) return;
      const report = await runCmd('hub_mcp_claim', {
        name: claim.name,
        source: claim.source,
        targets: [...claimPicked],
      });
      if (report === undefined) return;
      toast(reportText(report.steps) || '已收录进分发库');
      setClaim(null);
      refresh();
    });

  // 软件分组里的单平台移除：不进部署对话框，确认即删
  const removeSkillFrom = (name: string, key: string) =>
    runBusy(`remove:${name}:${key}`, async () => {
      const report = await runCmd('hub_skill_remove', { name, targets: [key] });

      if (report === undefined) return;
      toast(reportText(report.steps));
      refresh();
    });

  // 收录软件自带的一条技能进分发库（后端会记下来源）
  const takeSkill = (name: string, key: string) =>
    runBusy(`take:${name}`, async () => {
      const info = await runCmd('hub_skill_import', { target: key, name });
      if (info === undefined) return;
      toast(`已收录进分发库：${info.name}`);
      refresh();
    });

  // 一个软件分组里的自带技能一次收完
  const takeAllSkills = (names: string[], key: string) =>
    runBusy('take-all', async () => {
      if (names.length === 0) return;
      const report = await runCmd('hub_skill_import_many', { target: key, names });
      if (report === undefined) return;
      toast(
        report.errors.length
          ? `收录 ${report.imported.length} 个，${report.errors.length} 个失败：${report.errors[0]}`
          : `已收录进分发库：${report.imported.join('、')}`,
      );
      refresh();
    });

  // 首次读取要扫各软件的技能目录（~0.8s），这段时间把页面骨架先撑起来：
  // 卡片的形状比孤零零几行骨架更容易让人知道「正在读哪一页」。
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
  const labelOf = (key: string) => snap.targets.find((t) => t.key === key)?.label ?? key;
  const conflicts = snap.skills.filter((s) => s.states.some(([, state]) => state === 'stale'));
  const activeTarget = snap.targets.find((t) => t.key === tab);
  // 分发库的 MCP：只列本工具写过的条目（自带条目在各软件分组里，不进汇总）
  const mcpLibrary = snap.mcp.filter((m) => m.targets.length > 0);
  // 分发库里的技能按名字索引：软件分组的个人技能要显示它的来源
  const libraryByName = new Map(snap.skills.map((s) => [s.name, s]));

  const installed = activeTarget?.installed ?? [];
  const mine = installed.filter((s) => s.in_library);
  const builtin = installed.filter((s) => !s.in_library);
  const platformMcp = activeTarget ? snap.mcp.filter((m) => m.present.includes(tab)) : [];
  const myMcp = platformMcp.filter((m) => m.targets.includes(tab));
  const builtinMcp = platformMcp.filter((m) => !m.targets.includes(tab));

  // 一个分区只保留一个主操作：手动导入是主路径，从软件导入是次路径
  const importButtons = () => (
    <>
      <Button variant="primary" onClick={() => setManualOpen(true)}>
        手动导入技能
      </Button>
      <Button onClick={() => setImportPick(true)}>从软件导入</Button>
    </>
  );

  return (
    <div className="stagger flex flex-col gap-4">
      {/* 分发中心 = 分发库 + 本工具写过的 MCP；单个软件 = 该软件的技能副本与 MCP 配置 */}
      <Tabs
        label="分发范围"
        size="md"
        variant="solid"
        value={tab}
        className="self-start"
        onValueChange={setTab}
        items={[
          {
            value: 'distribute',
            label: '分发中心',
            hint: '技能与 MCP 的分发入口：把分发库部署到各软件',
          },
          ...snap.targets.map((t) => ({
            value: t.key,
            label: (
              <>
                {t.label}
                <span className="ml-1 tabular-nums opacity-70">· {t.skills}</span>
              </>
            ),
          })),
        ]}
      />

      {tab === 'distribute' && (
        <>
          {conflicts.length > 0 && (
            <Notice tone="warn" className="rounded-2xl px-4 py-2.5 text-xs">
              {conflicts.length} 个技能副本与库不一致，下次启动时会自动同步已部署的平台。
            </Notice>
          )}

          <div className="flex flex-wrap items-center justify-between gap-2">
            <SubTabs
              value={pane}
              onChange={(v) => setPane(v as 'skills' | 'mcp')}
              items={[
                { key: 'skills', label: `技能 ${snap.skills.length}` },
                { key: 'mcp', label: `MCP ${mcpLibrary.length}` },
              ]}
            />
            <span className="flex flex-wrap items-center gap-2">
              {pane === 'skills' ? (
                importButtons()
              ) : (
                <Button
                  variant="primary"
                  onClick={() => {
                    setMcpTargets(new Set());
                    setMcpOpen(true);
                  }}
                >
                  手动导入 MCP
                </Button>
              )}
            </span>
          </div>

          {pane === 'skills' && (
            <PaneCard
              title="分发清单"
              hint={`${snap.skills.length} 个技能 · 个人与收录统一维护`}
              actions={
                <span className="flex flex-wrap items-center gap-2 text-xs text-muted">
                  {/* 形状 + 颜色双通道（P2-10）：色觉障碍与灰度打印下也能分清三种状态 */}
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-line bg-card px-2 py-0.5"><i className="h-2.5 w-2.5 rounded-full bg-ok" />最新</span>
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-line bg-card px-2 py-0.5"><i className="h-2.5 w-2.5 rotate-45 bg-warn" />待更新</span>
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-line bg-card px-2 py-0.5"><i className="h-2.5 w-2.5 rounded-full border border-line-strong" />未部署</span>
                </span>
              }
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
                    key: 'states',
                    header: (
                      <div className="grid w-64 grid-cols-8">
                        {snap.targets.map((t) => (
                          <Hint key={t.key} content={t.label} focusable={false} className="cursor-help text-center text-[11px] leading-5 text-muted">
                            {CODE[t.key] ?? t.key}
                          </Hint>
                        ))}
                      </div>
                    ),
                    width: 272,
                    cell: (skill) => (
                      <div className="grid w-64 grid-cols-8">
                        {snap.targets.map((t) => {
                          const state = skill.states.find(([k]) => k === t.key)?.[1] ?? 'missing';
                          return (
                            <span key={t.key} className="flex h-7 w-full items-center justify-center">
                              <Tooltip content={`${t.label}：${STATE_LABEL[state] ?? state}`}>
                                <button
                                  className={`h-3 w-3 cursor-pointer transition-transform duration-[var(--dur-1)] hover:scale-125 ${
                                    state === 'synced'
                                      ? 'rounded-full bg-ok'
                                      : state === 'stale'
                                        ? 'rotate-45 bg-warn'
                                        : 'rounded-full border border-line-strong bg-transparent'
                                  }`}
                                  aria-label={`${skill.name} 在 ${t.label}：${STATE_LABEL[state] ?? state}，点击去该软件页`}
                                  onClick={() => setTab(t.key)}
                                />
                              </Tooltip>
                            </span>
                          );
                        })}
                      </div>
                    ),
                  },
                  {
                    key: 'ops',
                    header: '操作',
                    width: 96,
                    cell: (skill) => (
                      <Button size="sm" onClick={() => { setDeployName(skill.name); setPicked(new Set()); }}>
                        部署
                      </Button>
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
                    detail="手动导入自己准备的技能，或从已安装的软件里收录。"
                  />
                }
                rowClassName={() => 'group hover:bg-hover'}
              />
            </PaneCard>
          )}

          {pane === 'mcp' && (
            <PaneCard
              title="条目清单"
              hint={`${mcpLibrary.length} 条 · 本工具写入，可再次分发`}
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
                    key: 'targets',
                    header: '已分发到',
                    className: 'text-xs text-muted',
                    cell: (row) => <Clip text={row.targets.map(labelOf).join('、') || '—'} max="max-w-[200px]" />,
                  },
                  {
                    key: 'ops',
                    header: '操作',
                    width: 96,
                    cell: (row) => (
                      <span className="flex justify-end gap-1">
                        <Button
                          size="sm"
                          onClick={() => {
                            setMcpDeployName(row.name);
                            // 预选还没有这条的平台：已写入的不用再发
                            setMcpPicked(
                              new Set(
                                snap.targets.filter((t) => !row.present.includes(t.key)).map((t) => t.key),
                              ),
                            );
                          }}
                        >
                          部署
                        </Button>
                      </span>
                    ),
                  },
                ]}
                rows={mcpLibrary}
                rowKey={(row) => row.name}
                empty={
                  <StateBlock
                    kind="empty"
                    title="分发库里还没有 MCP 条目"
                    detail="点「手动导入 MCP」粘贴一份配置，或在某个软件的自带条目里收录。"
                  />
                }
                rowClassName={() => 'hover:bg-hover'}
              />
            </PaneCard>
          )}
        </>
      )}

      {activeTarget && (
        <>
          {/* 平台概览：数字做成胶囊指标，路径收到底部，避免一长串小字堆在标题旁 */}
          <div className="rounded-[20px] border border-line bg-bg/60 p-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <h2 className="text-md font-semibold text-fg">{activeTarget.label}</h2>
              <div className="flex flex-wrap gap-2">
                {[
                  { label: '技能', value: activeTarget.skills },
                  { label: '个人', value: mine.length },
                  { label: '自带', value: builtin.length },
                  { label: 'MCP', value: activeTarget.mcp },
                ].map((item) => (
                  <span
                    key={item.label}
                    className="inline-flex items-baseline gap-1.5 rounded-full border border-line bg-card px-3 py-1.5"
                  >
                    <span className="text-xl font-semibold tabular-nums text-fg">{item.value}</span>
                    <span className="text-xs text-muted">{item.label}</span>
                  </span>
                ))}
              </div>
            </div>
            <div className="mt-3 flex flex-col gap-1 text-xs text-muted">
              <Hint content={activeTarget.skill_dir} className="block truncate">
                技能目录：{activeTarget.skill_dir}
              </Hint>
              {activeTarget.mcp_file ? (
                <Hint content={activeTarget.mcp_file} className="block truncate">
                  MCP 配置：{activeTarget.mcp_file}
                </Hint>
              ) : (
                <span>MCP 仅在这个客户端内管理，没有可写的本地配置</span>
              )}
            </div>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3">
            <SubTabs
              value={pane}
              onChange={(v) => setPane(v as 'skills' | 'mcp')}
              items={[
                { key: 'skills', label: `技能 ${mine.length}` },
                { key: 'mcp', label: `MCP ${myMcp.length}` },
              ]}
            />
            <span className="flex flex-wrap items-center gap-2">
              {pane === 'skills' ? (
                importButtons()
              ) : activeTarget.mcp_file ? (
                <Button
                  variant="primary"
                  onClick={() => {
                    setMcpTargets(new Set([tab]));
                    setMcpOpen(true);
                  }}
                >
                  手动导入 MCP
                </Button>
              ) : (
                <Tag tone="muted" className="rounded-full px-2">仅应用内管理</Tag>
              )}
            </span>
          </div>

          {pane === 'skills' && (
            <>
              <PaneCard
                title="分发来的技能"
                hint={`${mine.length} 个 · 分发库在这个软件里的副本`}
              >
                <DataTable
                  dense
                  className="text-md [&_th]:py-2 [&_td]:py-2"
                  columns={[
                    {
                      key: 'name',
                      header: '技能',
                      cell: (inst) => {
                        const info = libraryByName.get(inst.name);
                        return (
                          <>
                            <Clip text={inst.name} max="max-w-[360px]" />
                            {info && !info.valid && <Tag tone="bad" className="rounded-full px-2">{info.reason}</Tag>}
                            {inst.description && (
                              <Hint content={inst.description} focusable={false} className="block max-w-[420px] truncate text-xs text-muted">
                                {inst.description}
                              </Hint>
                            )}
                          </>
                        );
                      },
                    },
                    {
                      key: 'origin',
                      header: '来源',
                      width: 128,
                      cell: (inst) => {
                        const info = libraryByName.get(inst.name);
                        return (
                          <SourceTag
                            kind={info?.origin === 'official' ? 'official' : 'manual'}
                            from={info?.origin_target}
                            label={labelOf}
                          />
                        );
                      },
                    },
                    {
                      key: 'sync',
                      header: '与库对账',
                      width: 96,
                      cell: (inst) => (
                        <Tag tone={inst.state === 'synced' ? 'ok' : 'warn'} className="rounded-full px-2">
                          {STATE_LABEL[inst.state] ?? inst.state}
                        </Tag>
                      ),
                    },
                    {
                      key: 'ops',
                      header: '操作',
                      width: 192,
                      cell: (inst) => (
                        <span className="flex gap-1">
                          {inst.state === 'stale' && (
                            <Button
                              size="sm"
                              onClick={() => {
                                setDeployName(inst.name);
                                setPicked(new Set([tab]));
                              }}
                            >
                              更新此副本
                            </Button>
                          )}
                          <Button
                            size="sm"
                            variant="danger"
                            loading={busy === `remove:${inst.name}:${tab}`}
                            disabled={!!busy}
                            onClick={async () => {
                              if (!(await confirmAction({ title: '确认操作', message: `从${activeTarget.label}移除「${inst.name}」？副本会先进回收站。`, danger: true }))) return;
                              void removeSkillFrom(inst.name, tab);
                            }}
                          >
                            移除
                          </Button>
                        </span>
                      ),
                    },
                  ]}
                  rows={mine}
                  rowKey={(inst) => inst.name}
                  empty={
                    <StateBlock
                      kind="empty"
                      title="这个软件还没有分发来的技能"
                      detail="回「分发中心」把技能部署过来；软件自带的技能在下方分区里。"
                    />
                  }
                  rowClassName={() => 'hover:bg-hover'}
                />
              </PaneCard>

              <PaneCard
                title="软件自带技能"
                hint={`${builtin.length} 个 · 不在分发库里，收录后才能跨软件分发`}
                actions={
                  <Button
                    size="sm"
                    loading={busy === 'take-all'}
                    disabled={builtin.length === 0 || !!busy}
                    onClick={() => void takeAllSkills(builtin.map((s) => s.name), tab)}
                  >
                    全部收录
                  </Button>
                }
              >
                <DataTable
                  dense
                  className="text-md [&_th]:py-2 [&_td]:py-2"
                  columns={[
                    {
                      key: 'name',
                      header: '技能',
                      cell: (inst) => (
                        <>
                          <Clip text={inst.name} max="max-w-[360px]" />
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
                      width: 112,
                      cell: (inst) => (
                        <Hint content="复制进分发库，之后就能像个人技能一样部署到其他软件" focusable={false}>
                          <Button
                            size="sm"
                            variant="ghost"
                            loading={busy === `take:${inst.name}`}
                            disabled={!!busy && busy !== `take:${inst.name}`}
                            onClick={() => void takeSkill(inst.name, tab)}
                          >
                            收录
                          </Button>
                        </Hint>
                      ),
                    },
                  ]}
                  rows={builtin}
                  rowKey={(inst) => inst.name}
                  empty={
                    <StateBlock
                      kind="empty"
                      title="没有自带技能"
                      detail="这个软件的技能目录里没有库里之外的东西。"
                    />
                  }
                  rowClassName={() => 'hover:bg-hover'}
                />
              </PaneCard>
            </>
          )}

          {pane === 'mcp' && !activeTarget.mcp_file && (
            <PaneCard title={`${activeTarget.label} 的 MCP`} hint="这个客户端没有可写的本地配置">
              <StateBlock
                kind="empty"
                title="只在应用内管理 MCP"
                detail={`${activeTarget.label} 的 MCP 配置不落在本地文件里（安装目录只有 mcp_helper.dll），本工具无法分发；技能分发不受影响。`}
              />
            </PaneCard>
          )}

          {pane === 'mcp' && !!activeTarget.mcp_file && (
            <>
              <PaneCard
                title="分发来的条目"
                hint={`${myMcp.length} 条 · 本工具写入，可在分发中心再分发`}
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
                      width: 80,
                      cell: (row) => <Tag tone={row.disabled ? 'warn' : 'ok'} className="rounded-full px-2">{row.disabled ? '停用' : '启用'}</Tag>,
                    },
                    {
                      key: 'ops',
                      header: '操作',
                      width: 144,
                      cell: (row) => (
                        <span className="flex justify-end gap-1">
                          <Button
                            size="sm"
                            onClick={() => {
                              setMcpDeployName(row.name);
                              setMcpPicked(
                                new Set(
                                  snap.targets.filter((t) => !row.present.includes(t.key)).map((t) => t.key),
                                ),
                              );
                            }}
                          >
                            部署
                          </Button>
                          <Button
                            size="sm"
                            variant="danger"
                            onClick={() => removeMcp(row.name, [tab])}
                            loading={busy === `mcp-remove:${row.name}`}
                            disabled={!!busy}
                          >
                            移除
                          </Button>
                        </span>
                      ),
                    },
                  ]}
                  rows={myMcp}
                  rowKey={(row) => row.name}
                  empty={
                    <StateBlock
                      kind="empty"
                      title="这个软件还没有分发来的 MCP"
                      detail="回「分发中心」部署，或点上方「手动导入 MCP」写一条进来。"
                    />
                  }
                  rowClassName={() => 'hover:bg-hover'}
                />
              </PaneCard>

              <PaneCard
                title="软件自带条目"
                hint={`${builtinMcp.length} 条 · 软件自己配置的，不在分发库里`}
              >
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
                      width: 112,
                      cell: (row) => (
                        <Hint content="收进分发库，之后就能部署到其他软件" focusable={false}>
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => {
                              setClaim({ name: row.name, source: tab });
                              setClaimPicked(
                                new Set(snap.targets.filter((t) => t.key !== tab && !row.present.includes(t.key)).map((t) => t.key)),
                              );
                            }}
                          >
                            收录
                          </Button>
                        </Hint>
                      ),
                    },
                  ]}
                  rows={builtinMcp}
                  rowKey={(row) => row.name}
                  empty={
                    <StateBlock
                      kind="empty"
                      title="没有自带 MCP 条目"
                      detail="这个软件的配置里都是本工具写入的条目。"
                    />
                  }
                  rowClassName={() => 'hover:bg-hover'}
                />
              </PaneCard>
            </>
          )}
        </>
      )}

      {/* 部署对话框：选平台 → 无冲突直接写；冲突时给「覆盖」确认（契约 16）。
          已部署（synced）的平台锁成「已勾选且不可改」，避免重复部署；
          移除不放在这里——到对应软件页的行内按钮做，部署与移除不再混在一起。 */}
      <Dialog
        open={deployName !== null}
        title={`部署「${deployName ?? ''}」到软件`}
        onClose={() => setDeployName(null)}
        footer={
          <>
            <Button onClick={() => setDeployName(null)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              disabled={picked.size === 0 || !!busy}
              loading={busy === 'deploy'}
              onClick={() => deploy(false)}
            >
              部署
            </Button>
          </>
        }
      >
        <TargetPicker
          targets={snap.targets}
          picked={picked}
          onToggle={(key) => toggle(picked, key, setPicked)}
          onAll={(keys) => setPicked(new Set(keys))}
          locked={
            new Set(
              (snap.skills.find((s) => s.name === deployName)?.states ?? [])
                .filter(([, st]) => st === 'synced')
                .map(([k]) => k),
            )
          }
          hints={Object.fromEntries(
            (snap.skills.find((s) => s.name === deployName)?.states ?? [])
              .filter(([, st]) => st === 'stale')
              .map(([k]) => [k, '待更新']),
          )}
        />
        <p className="mt-3 text-xs text-muted">
          已部署的平台不可重复选择；写入同名但内容不同的副本时会报冲突，不会静默覆盖。
        </p>

        {/* 覆盖是例外操作，收进分隔线下的次级区 */}
        <div className="mt-4 border-t border-line pt-3">
          <p className="mb-2 text-xs text-muted">目标已有同名但内容不同的副本时，可强制覆盖：</p>
          <Button
            size="sm"
            variant="danger"
            onClick={() => deploy(true)}
            disabled={picked.size === 0 || !!busy}
            loading={busy === 'deploy'}
          >
            强制覆盖部署
          </Button>
        </div>
      </Dialog>

      <ImportDialog open={importPick} onClose={() => setImportPick(false)} targets={snap.targets} />
      <ManualSkillDialog open={manualOpen} onClose={() => setManualOpen(false)} />

      <Dialog
        open={mcpOpen}
        title="手动导入 MCP"
        subtitle="粘贴一份 MCP 配置，写入选中的软件；写进去的条目会进分发库，可再分发到其他软件"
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
              disabled={!mcpText.trim() || mcpTargets.size === 0 || !!busy}
              loading={busy === 'mcp'}
            >
              写入选中软件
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
        <div className="mt-3">
          <TargetPicker
            targets={snap.targets}
            picked={mcpTargets}
            onToggle={(key) => toggle(mcpTargets, key, setMcpTargets)}
            onAll={(keys) => setMcpTargets(new Set(keys))}
          />
        </div>
      </Dialog>

      {/* MCP 行「部署」：把已有条目写到更多平台；源条目由后端从所在平台读回 */}
      <Dialog
        open={mcpDeployName !== null}
        title={`部署「${mcpDeployName ?? ''}」到其他软件`}
        onClose={() => setMcpDeployName(null)}
        footer={
          <>
            <Button onClick={() => setMcpDeployName(null)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              disabled={mcpPicked.size === 0 || !!busy}
              loading={busy === 'mcp-deploy'}
              onClick={deployMcp}
            >
              部署
            </Button>
          </>
        }
      >
        <TargetPicker
          targets={snap.targets}
          picked={mcpPicked}
          onToggle={(key) => toggle(mcpPicked, key, setMcpPicked)}
          onAll={(keys) => setMcpPicked(new Set(keys))}
          locked={new Set(snap.mcp.find((m) => m.name === mcpDeployName)?.present ?? [])}
          lockedLabel="已存在"
        />
        <p className="mt-3 text-xs text-muted">
          已存在的平台不可重复写入；内容从来源平台读回，遇到同名冲突会提示，不会静默覆盖。
        </p>
      </Dialog>

      {/* 收录软件自带的 MCP：来源软件固定（原位打标记），其余软件由用户挑 */}
      <Dialog
        open={claim !== null}
        title={`收录「${claim?.name ?? ''}」到分发库`}
        subtitle="收录后它算本工具管理的条目，可以从分发中心再部署到其他软件"
        onClose={() => setClaim(null)}
        footer={
          <>
            <Button onClick={() => setClaim(null)} disabled={!!busy}>
              取消
            </Button>
            <Button
              variant="primary"
              disabled={!!busy}
              loading={busy === 'mcp-claim'}
              onClick={claimMcp}
            >
              收录
            </Button>
          </>
        }
      >
        <p className="mb-2 text-xs text-muted">
          来源：{claim ? labelOf(claim.source) : ''}，配置原样保留。勾选要同时写入的其他平台：
        </p>
        <TargetPicker
          targets={snap.targets}
          picked={claimPicked}
          onToggle={(key) => toggle(claimPicked, key, setClaimPicked)}
          onAll={(keys) => setClaimPicked(new Set(keys))}
          locked={claim ? new Set([claim.source]) : undefined}
          lockedLabel="来源"
        />
      </Dialog>
    </div>
  );
}
