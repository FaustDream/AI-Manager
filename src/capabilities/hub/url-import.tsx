// 链接导入：下载 http(s) 链接内容，保存进项目分发库。
// 技能 / MCP 各一个入口，共用同一段表单与忙碌态；两者只有命令和回执不同。
import { useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { Button, Input } from '@/components/ui';
import { Dialog } from '@/components/ui/dialog';
import { runCmd, useBusy } from '@/lib/cmd';
import { toast } from '@/components/ui/toast';
import { reportSummary } from './report-summary';

function UrlImportDialog({
  kind,
  open,
  onClose,
  targets,
}: {
  kind: 'skill' | 'mcp';
  open: boolean;
  onClose: () => void;
  /** MCP 链接内容和已有条目一起写入这些平台；技能不需要。 */
  targets?: string[];
}) {
  const qc = useQueryClient();
  const [url, setUrl] = useState('');
  const { busy, run } = useBusy();
  const isSkill = kind === 'skill';
  const busyKey = `${kind}-url`;

  const submit = () =>
    run(busyKey, async () => {
      const value = url.trim();
      if (!/^https?:\/\//i.test(value)) {
        toast('请输入以 http:// 或 https:// 开头的链接');
        return;
      }
      if (isSkill) {
        const info = await runCmd('hub_skill_import_url', { url: value });
        if (info === undefined) return;
        toast(`已下载并保存进分发库：${info.name}\n${info.description}`);
      } else {
        const result = await runCmd('hub_mcp_import_url', { url: value, targets: targets ?? [] });
        if (result === undefined) return;
        const summary = reportSummary(result.report.steps, {
          success: '写入成功',
          action: '写入',
        });
        toast(`已下载并保存进分发库：${result.names.join('、')}；${summary}`);
      }
      setUrl('');
      await qc.invalidateQueries({ queryKey: ['hub'] });
      onClose();
    });

  return (
    <Dialog
      open={open}
      title={isSkill ? '链接导入技能' : '链接导入 MCP'}
      subtitle="下载链接内容并保存进项目分发库，之后就能部署到各软件"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={!!busy}>
            取消
          </Button>
          <Button
            variant="primary"
            onClick={submit}
            disabled={!url.trim() || !!busy}
            loading={busy === busyKey}
          >
            下载并导入
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <label className="flex flex-col gap-1.5" htmlFor={`${kind}-import-url`}>
          <span className="text-xs font-medium text-fg2">下载链接</span>
          <Input
            id={`${kind}-import-url`}
            type="url"
            inputMode="url"
            value={url}
            onChange={(event) => setUrl(event.target.value)}
            placeholder={isSkill ? 'https://example.com/SKILL.md' : 'https://example.com/mcp-servers.json'}
            className="rounded-full px-3 font-mono"
          />
        </label>
        <p className="text-xs leading-5 text-muted">
          下载链接内容并保存进项目分发库；{isSkill ? '技能按 SKILL.md 里声明的 name 建条目，库里已有同名时不会覆盖。' : 'MCP 按配置里的条目名建条目，遇到同名冲突不会静默覆盖。'}
        </p>
      </div>
    </Dialog>
  );
}

export function SkillUrlDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  return <UrlImportDialog kind="skill" open={open} onClose={onClose} />;
}

export function McpUrlDialog({
  open,
  onClose,
  targets,
}: {
  open: boolean;
  onClose: () => void;
  targets: string[];
}) {
  return <UrlImportDialog kind="mcp" open={open} onClose={onClose} targets={targets} />;
}

/**
 * 本地文件导入 MCP：已经下载到本机的配置文件，填完整路径即可。
 * 与链接导入、粘贴配置共用同一份汇报口径，后端读文件当配置解析。
 */
export function McpLocalDialog({
  open,
  onClose,
  targets,
}: {
  open: boolean;
  onClose: () => void;
  targets: string[];
}) {
  const qc = useQueryClient();
  const [path, setPath] = useState('');
  const { busy, run } = useBusy();

  const submit = () =>
    run('mcp-local', async () => {
      const value = path.trim();
      if (!value) return;
      const result = await runCmd('hub_mcp_import_local', { path: value, targets });
      if (result === undefined) return;
      const summary = reportSummary(result.report.steps, {
        success: '写入成功',
        action: '写入',
      });
      toast(`已导入本地文件：${result.names.join('、')}；${summary}`);
      setPath('');
      await qc.invalidateQueries({ queryKey: ['hub'] });
      onClose();
    });

  return (
    <Dialog
      open={open}
      title="本地文件导入 MCP"
      subtitle="读取本机上的 MCP 配置文件，写入所有支持本地配置的软件"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={!!busy}>
            取消
          </Button>
          <Button
            variant="primary"
            onClick={submit}
            disabled={!path.trim() || !!busy}
            loading={busy === 'mcp-local'}
          >
            导入并写入
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <label className="flex flex-col gap-1.5" htmlFor="mcp-local-path">
          <span className="text-xs font-medium text-fg2">配置文件完整路径</span>
          <Input
            id="mcp-local-path"
            value={path}
            onChange={(event) => setPath(event.target.value)}
            placeholder="D:\downloads\mcp-servers.json"
            className="rounded-full px-3 font-mono"
          />
        </label>
        <p className="text-xs leading-5 text-muted">
          支持常见的 MCP 配置格式（如 {"{ mcpServers: … }"}）。文件只读入不改动，写入前各软件原配置会先备份进回收站；同名冲突不会静默覆盖。
        </p>
      </div>
    </Dialog>
  );
}
