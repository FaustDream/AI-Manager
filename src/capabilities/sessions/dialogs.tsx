// 会话的三个编辑弹窗：本地改名（锁定）、标签编辑、未命名会话批量治理。
// 都只写本地标记（marks / session_tag），客户端与扫描无感。
import { useEffect, useMemo, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { Checkbox, Input } from '@/components/ui/form';
import { Hint } from '@/components/ui';
import { queryCmd, runCmd } from '@/lib/cmd';
import type { SessionRow } from '@/lib/types';
import { toast } from '@/components/ui/toast';
import { selectableSuggestionCount } from './suggestion-state';

/** 本地改名。空标题 = 恢复客户端原标题（按钮文案随之变化）。 */
export function RenameDialog({
  keyId,
  current,
  renamed,
  onClose,
  onDone,
}: {
  keyId: string;
  current: string;
  renamed: boolean;
  onClose: () => void;
  onDone: () => void;
}) {
  const [draft, setDraft] = useState(renamed ? current : '');
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    setBusy(true);
    const title = draft.trim();
    // 手动改名即锁定：扫描永不覆盖；清空 = 恢复原标题
    const ok = (await runCmd('session_rename', { key: keyId, title: title || null })) !== undefined;
    setBusy(false);
    if (!ok) return;
    toast(title ? `已重命名（本地命名不会被扫描覆盖）` : '已恢复客户端原标题');
    onDone();
    onClose();
  };

  return (
    <Dialog
      open
      title="重命名会话"
      subtitle="只改本工具里的显示名，客户端里的标题不动；改名后扫描不会覆盖。"
      footer={
        <>
          {renamed && (
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setDraft('')}>
              恢复原标题
            </Button>
          )}
          <span className="flex-1" />
          <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button size="sm" disabled={busy || (!renamed && draft.trim() === '')} onClick={submit}>
            保存
          </Button>
        </>
      }
      onClose={onClose}
    >
      <div className="sessions-dialog-form">
        {!renamed && (
          <p className="sessions-dialog-label">客户端标题：{current || '（无标题）'}</p>
        )}
        <Input
          autoFocus
          value={draft}
          placeholder={renamed ? '' : '输入新的显示名…'}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && draft.trim()) void submit();
          }}
        />
      </div>
    </Dialog>
  );
}

/** 会话 ID：展示客户端会话 ID 与完整行标识，逐项可复制。只读，不改任何数据。 */
export function SessionIdsDialog({
  keyId,
  row,
  onClose,
}: {
  keyId: string;
  row: SessionRow;
  onClose: () => void;
}) {
  const fields = [
    { label: '会话 ID', value: row.session_id },
    { label: '来源标识', value: row.source_key },
    { label: '平台', value: row.source_label },
    { label: '类型', value: row.kind },
    { label: '完整标识', value: keyId },
  ];
  const copy = (value: string) => {
    void navigator.clipboard.writeText(value);
    toast('已复制');
  };

  return (
    <Dialog
      open
      title="会话 ID"
      subtitle="完整标识含账号维度，用于定位与排查；此处只读，不改会话。"
      footer={
        <Button size="sm" variant="ghost" onClick={onClose}>
          关闭
        </Button>
      }
      onClose={onClose}
    >
      <div className="sessions-dialog-form">
        {fields.map((field) => (
          <div key={field.label} className="sessions-id-row">
            <span className="sessions-dialog-label">{field.label}</span>
            <code className="sessions-id-value">{field.value || '—'}</code>
            <Button
              size="sm"
              variant="ghost"
              aria-label={`复制${field.label}`}
              onClick={() => copy(field.value)}
            >
              复制
            </Button>
          </div>
        ))}
      </div>
    </Dialog>
  );
}

/** 标签编辑：打开时取回这条会话的真实标签（保存是全量替换，不取回就会清空已有标签）。 */
export function TagsDialog({
  keyId,
  allTags,
  onClose,
  onDone,
}: {
  keyId: string;
  allTags: string[];
  onClose: () => void;
  onDone: () => void;
}) {
  // null = 还在读；读失败时保持 null 并置 loadErr，绝不拿空标签去全量替换
  const [draft, setDraft] = useState<string[] | null>(null);
  const [loadErr, setLoadErr] = useState(false);
  const [input, setInput] = useState('');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    queryCmd('session_tags_of', { key: keyId })
      .then((tags) => {
        if (alive) setDraft(tags);
      })
      .catch(() => {
        if (alive) setLoadErr(true);
      });
    return () => {
      alive = false;
    };
  }, [keyId]);

  const toggle = (tag: string) =>
    setDraft((prev) =>
      prev === null ? prev : prev.includes(tag) ? prev.filter((t) => t !== tag) : [...prev, tag],
    );

  const addFromInput = () => {
    const tag = input.trim();
    if (tag) setDraft((prev) => (prev === null || prev.includes(tag) ? prev : [...prev, tag]));
    setInput('');
  };

  const submit = async () => {
    if (draft === null) return;
    setBusy(true);
    const ok = (await runCmd('session_tag_set', { key: keyId, tags: draft })) !== undefined;
    setBusy(false);
    if (!ok) return;
    toast(draft.length ? `已设置 ${draft.length} 个标签` : '已清空标签');
    onDone();
    onClose();
  };

  return (
    <Dialog
      open
      title="会话标签"
      subtitle="标签只存在本工具里；同一会话可挂多个。"
      footer={
        <>
          <span className="flex-1" />
          <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          {/* 标签没读回来之前不许保存：否则会用空集全量替换、清空已有标签 */}
          <Button size="sm" disabled={busy || draft === null} onClick={submit}>
            保存
          </Button>
        </>
      }
      onClose={onClose}
    >
      {loadErr ? (
        <p className="sessions-dialog-label text-bad-strong">
          读取这条会话的现有标签失败。为避免误清空，暂不能保存——请关闭后重试。
        </p>
      ) : draft === null ? (
        <p className="sessions-dialog-label">正在读取现有标签…</p>
      ) : (
        <div className="sessions-dialog-form">
          {(draft.length > 0 || allTags.length > 0) && (
            <div className="sessions-chips">
              {draft
                .filter((tag) => !allTags.includes(tag))
                .map((tag) => (
                  <Chip key={tag} label={tag} active onClick={() => toggle(tag)} />
                ))}
              {allTags.map((tag) => (
                <Chip key={tag} label={tag} active={draft.includes(tag)} onClick={() => toggle(tag)} />
              ))}
            </div>
          )}
          <div className="flex items-center gap-2">
            <Input
              autoFocus
              className="flex-1"
              value={input}
              placeholder="输入标签，回车添加…"
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  addFromInput();
                }
              }}
            />
            <Button size="sm" variant="ghost" disabled={!input.trim()} onClick={addFromInput}>
              添加
            </Button>
          </div>
        </div>
      )}
    </Dialog>
  );
}

function Chip({ label, active, onClick }: { label: string; active: boolean; onClick: () => void }) {
  return (
    <button type="button" className="sessions-chip" onClick={onClick} aria-pressed={active}>
      {label}
    </button>
  );
}

export interface SuggestItem {
  key: string;
  /** 客户端原标题（多半是「（未命名会话）」占位） */
  current: string;
  /** 建议标题（首条用户消息截短），可编辑 */
  suggestion: string;
  /** 是否采纳这一条 */
  checked: boolean;
}

/** 未命名会话批量治理：后端出建议（首条用户消息），人工确认后批量写入本地命名。 */
export function SuggestTitlesDialog({
  items: initial,
  onClose,
  onDone,
}: {
  items: SuggestItem[];
  onClose: () => void;
  onDone: (applied: number) => void;
}) {
  const [items, setItems] = useState<SuggestItem[]>(initial);
  const [busy, setBusy] = useState(false);
  const checkedCount = useMemo(() => items.filter((i) => i.checked && i.suggestion.trim()).length, [items]);
  const selectableCount = useMemo(() => selectableSuggestionCount(items), [items]);

  const submit = async () => {
    setBusy(true);
    let applied = 0;
    for (const item of items) {
      const title = item.suggestion.trim();
      if (!item.checked || !title) continue;
      const ok = (await runCmd('session_rename', { key: item.key, title })) !== undefined;
      if (ok) applied += 1;
    }
    setBusy(false);
    toast(`已为 ${applied} 条未命名会话设置本地命名`);
    onDone(applied);
    onClose();
  };

  return (
    <Dialog
      open
      wide
      title="为未命名会话生成标题建议"
      subtitle="建议取自每条会话的第一句提问；确认后才写入，不满意可以改。"
      footer={
        <>
          <Button
            size="sm"
            variant="ghost"
            disabled={busy || selectableCount === 0}
            onClick={() =>
              setItems((prev) =>
                prev.map((i) => ({ ...i, checked: i.suggestion.trim().length > 0 })),
              )
            }
          >
            全选
          </Button>
          <span className="flex-1" />
          <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button size="sm" disabled={busy || checkedCount === 0} onClick={submit}>
            应用（{checkedCount}）
          </Button>
        </>
      }
      onClose={onClose}
    >
      <div className="sessions-dialog-form">
        {items.length === 0 && (
          <p className="ss-subtle py-4 text-center">这些会话没能解析出第一句提问，先去客户端里聊两句再来。</p>
        )}
        {items.map((item, index) => (
          <div key={item.key} className="sessions-suggest-row">
            <Checkbox
              checked={item.checked}
              onChange={() =>
                setItems((prev) => prev.map((i, i2) => (i2 === index ? { ...i, checked: !i.checked } : i)))
              }
            />
            <Hint
              content={item.current}
              focusable={false}
              className="sessions-suggest-current truncate"
            >
              {item.current || '（无标题）'}
            </Hint>
            <Input
              className="min-w-0 flex-1 text-sm"
              value={item.suggestion}
              onChange={(e) =>
                setItems((prev) => prev.map((i, i2) => (i2 === index ? { ...i, suggestion: e.target.value } : i)))
              }
            />
          </div>
        ))}
      </div>
    </Dialog>
  );
}

/** 拉标题建议：keys → 建议列表（拿不到建议的会话跳过）。 */
export async function fetchSuggestions(
  keys: string[],
): Promise<SuggestItem[] | null> {
  const suggestions = await runCmd('session_suggest_titles', { keys });
  if (suggestions === undefined) return null;
  return suggestions.map(([key, title]) => ({
    key,
    current: '',
    suggestion: title,
    checked: true,
  }));
}
