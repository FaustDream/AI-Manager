// 新建 / 编辑清单弹窗：选项（色板、视图类型、清单类型）全部来自 dida_list_options，
// 文件夹来自快照 groups；保存走 dida_project_save。
//
// 「在智能清单中显示」只是本机 kv 视图配置，不写回滴答平台，文案不暗示平台字段。
import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { Field, Input, Picker, Switch } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import { runCmd } from '@/lib/cmd';
import type {
  DidaProject,
  DidaProjectGroup,
  DidaProjectInput,
  DidaListOptions,
} from '@/lib/types';

export function ProjectDialog({
  open,
  editing,
  options,
  groups,
  onClose,
  onSaved,
}: {
  open: boolean;
  /** null = 新建；否则回填并走更新。 */
  editing: DidaProject | null;
  options: DidaListOptions | null;
  groups: DidaProjectGroup[];
  onClose: () => void;
  onSaved: (project: DidaProject) => void;
}) {
  const [name, setName] = useState('');
  const [color, setColor] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<string | null>(null);
  const [groupId, setGroupId] = useState<string | null>(null);
  const [kind, setKind] = useState<string | null>(null);
  const [showInSmart, setShowInSmart] = useState(true);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    if (!open) return;
    setName(editing?.name ?? '');
    setColor(editing?.color ?? null);
    setViewMode(editing?.view_mode ?? null);
    setGroupId(editing?.group_id ?? null);
    setKind(editing?.kind ?? null);
    setShowInSmart(editing?.show_in_smart_list ?? true);
    setSaving(false);
  }, [open, editing]);

  const save = async () => {
    if (!name.trim()) {
      toast('请填写清单名称');
      return;
    }
    setSaving(true);
    const input: DidaProjectInput = {
      id: editing?.id ?? '',
      name: name.trim(),
      color,
      view_mode: viewMode,
      kind,
      group_id: groupId,
      show_in_smart_list: showInSmart,
    };
    const next = await runCmd('dida_project_save', { input });
    setSaving(false);
    if (!next) return;
    onSaved(next);
    toast(editing ? '清单已更新' : `已创建清单「${next.name}」`);
  };

  const folderOptions = [
    { value: '', label: '无文件夹' },
    ...groups.map((g) => ({ value: g.id, label: g.name })),
  ];

  return (
    <Dialog
      open={open}
      wide
      title={editing ? '编辑清单' : '新建清单'}
      subtitle="颜色、视图与类型来自滴答平台；智能清单开关只影响本机聚合"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" loading={saving} onClick={() => void save()}>
            保存
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        {/* 基本信息：清单自身的身份，名称与颜色 */}
        <section className="rounded-xl border border-line bg-sunken/40 p-3.5">
          <h4 className="mb-3 text-xs font-semibold uppercase tracking-wider text-muted">基本信息</h4>
          <div className="flex flex-col gap-4">
            <Field label="清单名称" htmlFor="dida-project-name">
              <Input
                id="dida-project-name"
                value={name}
                onChange={(event) => setName(event.target.value)}
                placeholder="要建一个什么清单"
              />
            </Field>

            <Field label="清单颜色" hint="从平台色板里选一种，留空为默认色">
              <div className="flex flex-wrap items-center gap-2 pt-1">
                {(options?.colors ?? []).map((c) => {
                  const active = color === c.value;
                  return (
                    <button
                      key={c.value}
                      type="button"
                      aria-label={`颜色：${c.label}`}
                      aria-pressed={active}
                      onClick={() => setColor(active ? null : c.value)}
                      className={
                        'grid h-6 w-6 place-items-center rounded-full border transition-colors duration-[var(--dur-1)] ' +
                        (active
                          ? 'border-accent ring-2 ring-accent/30 ring-offset-1 ring-offset-bg'
                          : 'border-line hover:border-line-strong')
                      }
                      style={{ backgroundColor: c.value }}
                    />
                  );
                })}
                {color === null && (
                  <button
                    type="button"
                    aria-pressed
                    onClick={() => setColor(null)}
                    className="inline-flex h-6 items-center text-xs text-muted underline underline-offset-2"
                  >
                    默认色
                  </button>
                )}
              </div>
            </Field>
          </div>
        </section>

        {/* 平台选项：来自滴答平台的枚举与归属 */}
        <section className="rounded-xl border border-line bg-sunken/40 p-3.5">
          <h4 className="mb-3 text-xs font-semibold uppercase tracking-wider text-muted">平台选项</h4>
          <div className="flex flex-col gap-4">
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label="视图类型" htmlFor="dida-project-view-mode">
                <Picker
                  id="dida-project-view-mode"
                  label="视图类型"
                  value={viewMode ?? ''}
                  onValueChange={setViewMode}
                  options={[
                    { value: '', label: '默认' },
                    ...(options?.view_modes ?? []).map((o) => ({ value: o.value, label: o.label })),
                  ]}
                />
              </Field>
              <Field label="清单类型" htmlFor="dida-project-kind" hint="创建后不可更改">
                <Picker
                  id="dida-project-kind"
                  label="清单类型"
                  value={kind ?? ''}
                  disabled={!!editing}
                  onValueChange={setKind}
                  options={[
                    { value: '', label: '默认' },
                    ...(options?.kinds ?? []).map((o) => ({ value: o.value, label: o.label })),
                  ]}
                />
              </Field>
            </div>

            <Field label="文件夹" htmlFor="dida-project-group">
              <Picker
                id="dida-project-group"
                label="文件夹"
                value={groupId ?? ''}
                onValueChange={(next) => setGroupId(next || null)}
                options={folderOptions}
              />
            </Field>
          </div>
        </section>

        {/* 本机设置：只影响本机聚合，不写回滴答 */}
        <section className="rounded-xl border border-line bg-sunken/40 p-3.5">
          <h4 className="mb-3 text-xs font-semibold uppercase tracking-wider text-muted">本机设置</h4>
          <div className="flex items-center justify-between gap-3 rounded-md border border-line bg-bg px-2.5 py-2">
            <div className="min-w-0">
              <span className="text-sm text-fg2">在智能清单中显示</span>
              <p className="mt-1 text-xs leading-relaxed text-muted">
                本机视图配置：关闭后该清单不参与本工具「全部清单」聚合，不会写到滴答平台。
              </p>
            </div>
            <Switch
              checked={showInSmart}
              onCheckedChange={setShowInSmart}
              label="在智能清单中显示"
            />
          </div>
        </section>
      </div>
    </Dialog>
  );
}
