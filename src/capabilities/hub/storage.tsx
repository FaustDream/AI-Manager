// 会话存储原始清单：各平台放会话的库文件、正文文件与相关文件夹原样列出。
// 不做正文解析、不做状态归一，只回答「东西落在哪、多大、什么时候动过」，可逐条删除。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { RefreshCw } from 'lucide-react';
import type { ReactNode } from 'react';
import { confirmAction } from '@/components/ui/confirm';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { errText } from '@/lib/ipc';
import { fmtSize } from '@/lib/format';
import { Button } from '@/components/ui/button';
import { DataTable } from '@/components/ui/table';
import { Hint, StateBlock, Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import type { SessionFileEntry, SessionFileReport } from '@/lib/types';

function fmtTime(ms: number): string {
  if (!ms) return '—';
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function Card({
  title,
  hint,
  actions,
  children,
}: {
  title: string;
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

export function SessionStoragePane() {
  const qc = useQueryClient();
  const { busy, run } = useBusy();
  const files = useQuery<SessionFileReport>({
    queryKey: ['session-files'],
    queryFn: () => queryCmd('session_files_scan'),
  });

  const refresh = () => qc.invalidateQueries({ queryKey: ['session-files'] });

  const remove = (entry: SessionFileEntry) =>
    run(`delete:${entry.path}`, async () => {
      const report = await runCmd('session_files_delete', { paths: [entry.path] });
      if (report === undefined) return;
      if (report.errors.length) {
        toast(`删除失败：${report.errors[0]}`);
      } else {
        toast(`已移到回收站：${entry.name}`);
      }
      refresh();
    });

  if (files.isLoading) {
    return (
      <Card title="会话存储">
        <div className="px-4 py-6 text-xs text-muted" aria-busy="true">
          正在清点各平台的会话存储…
        </div>
      </Card>
    );
  }
  if (files.isError) {
    return (
      <Card title="会话存储">
        <StateBlock
          kind="error"
          title="读会话存储失败"
          detail={errText(files.error)}
          onRetry={() => files.refetch()}
        />
      </Card>
    );
  }

  const data = files.data!;
  // 按平台分组，组内保持后端给的顺序（根目录 → 子节点）
  const groups = new Map<string, SessionFileEntry[]>();
  for (const entry of data.entries) {
    const list = groups.get(entry.platform) ?? [];
    list.push(entry);
    groups.set(entry.platform, list);
  }

  return (
    <Card
      title="会话存储"
      hint={`${data.entries.length} 项 · ${groups.size} 个平台 · 原样列出，不做解析；每个根目录最多列 600 项`}
      actions={
        <Button
          size="sm"
          variant="ghost"
          loading={files.isFetching && !files.isLoading}
          onClick={() => void refresh()}
        >
          <RefreshCw size={16} aria-hidden />
          重新清点
        </Button>
      }
    >
      {groups.size === 0 ? (
        <StateBlock
          kind="empty"
          title="没有发现会话存储"
          detail="各平台目录里没有可列的会话文件或文件夹。"
        />
      ) : (
        [...groups.entries()].map(([platform, rows]) => (
          <div key={platform} className="border-b border-line last:border-b-0">
            <div className="flex flex-wrap items-baseline gap-2 bg-bg/60 px-4 py-2">
              <h3 className="text-sm font-semibold text-fg">{platform}</h3>
              <span className="text-xs text-muted">{rows.length} 项</span>
            </div>
            <DataTable
              dense
              className="text-md [&_th]:py-2 [&_td]:py-2"
              columns={[
                {
                  key: 'name',
                  header: '名称',
                  cell: (row) => (
                    <span className="inline-flex items-center gap-2">
                      <span className="max-w-[260px] truncate align-bottom" title={row.name}>
                        {row.name}
                      </span>
                      <Tag tone={row.kind === 'dir' ? 'warn' : 'ok'} className="rounded-full px-2">
                        {row.kind === 'dir' ? '文件夹' : '文件'}
                      </Tag>
                    </span>
                  ),
                },
                {
                  key: 'group',
                  header: '类别',
                  width: 96,
                  className: 'text-xs text-muted',
                  cell: (row) => row.group,
                },
                {
                  key: 'path',
                  header: '路径',
                  className: 'font-mono text-xs text-muted',
                  cell: (row) => (
                    <Hint content={row.path} focusable={false}>
                      <span className="inline-block max-w-[420px] truncate align-bottom">{row.path}</span>
                    </Hint>
                  ),
                },
                {
                  key: 'size',
                  header: '大小',
                  width: 80,
                  className: 'text-xs tabular-nums text-muted',
                  cell: (row) => (row.kind === 'dir' ? '—' : fmtSize(row.size)),
                },
                {
                  key: 'modified',
                  header: '修改时间',
                  width: 132,
                  className: 'text-xs tabular-nums text-muted',
                  cell: (row) => fmtTime(row.modified),
                },
                {
                  key: 'ops',
                  header: '操作',
                  width: 88,
                  cell: (row) => (
                    <Button
                      size="sm"
                      variant="ghost"
                      loading={busy === `delete:${row.path}`}
                      disabled={!!busy}
                      onClick={async () => {
                        const ok = await confirmAction({
                          title: '删除会话存储条目',
                          message: `把「${row.name}」移到回收站？${row.kind === 'dir' ? '整个文件夹会一起移走。' : ''}\n路径：${row.path}`,
                          danger: true,
                          okText: '删除',
                        });
                        if (ok) void remove(row);
                      }}
                    >
                      删除
                    </Button>
                  ),
                },
              ]}
              rows={rows}
              rowKey={(row) => row.path}
              rowClassName={() => 'hover:bg-hover'}
            />
          </div>
        ))
      )}
    </Card>
  );
}
