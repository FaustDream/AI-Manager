// 导出弹窗：格式 / 布局 / 列选择 / 范围。
//
// 列定义由后端 `orders_export_columns` 给（单一来源），页面不另写表头。

import { useEffect, useMemo, useState } from 'react';
import { Button, Checkbox, Dialog, Picker, cn } from '@/components/ui';
import type { ExportColumn } from '@/lib/types';
import { exportTargetCount } from './export-state';

export interface ExportOptions {
  format: 'xlsx' | 'csv';
  layout: 'single' | 'multi-sheet';
  columns: string[];
  scope: 'filtered' | 'selected';
}

/** 核心列数量：默认只勾这些，扩展列按需加。 */
const CORE_COLUMNS = 19;

export function ExportDialog({
  open,
  onClose,
  columns,
  filteredCount,
  selectedCount,
  busy,
  onExport,
}: {
  open: boolean;
  onClose: () => void;
  columns: ExportColumn[];
  filteredCount: number;
  selectedCount: number;
  busy: boolean;
  onExport: (options: ExportOptions) => void;
}) {
  const [format, setFormat] = useState<'xlsx' | 'csv'>('xlsx');
  const [layout, setLayout] = useState<'single' | 'multi-sheet'>('single');
  const [scope, setScope] = useState<'filtered' | 'selected'>(
    selectedCount > 0 ? 'selected' : 'filtered',
  );
  const [picked, setPicked] = useState<string[]>([]);

  const targetCount = exportTargetCount(scope, filteredCount, selectedCount);

  const defaultKeys = useMemo(
    () => columns.slice(0, CORE_COLUMNS).map((column) => column.key),
    [columns],
  );

  // 列定义是异步拿到的：第一次打开时补默认勾选
  useEffect(() => {
    if (open && columns.length && picked.length === 0) {
      setPicked(defaultKeys);
    }
  }, [open, columns.length, defaultKeys, picked.length]);

  useEffect(() => {
    if (open) setScope(selectedCount > 0 ? 'selected' : 'filtered');
  }, [open, selectedCount]);

  const toggle = (key: string) => {
    setPicked((current) =>
      current.includes(key) ? current.filter((item) => item !== key) : [...current, key],
    );
  };

  return (
    <Dialog
      open={open}
      title="导出订单"
      subtitle="列选择与筛选条件都会生效；文件写到数据目录的 exports/orders 下。"
      onClose={onClose}
      xwide
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!picked.length || targetCount === 0}
            onClick={() => onExport({ format, layout, columns: picked, scope })}
          >
            导出 {targetCount} 单
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <div className="flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-1.5 text-sm text-fg2">
            范围
            <Picker
              value={scope}
              onValueChange={(value) => setScope(value as 'filtered' | 'selected')}
              size="sm"
              label="导出范围"
              options={[
                { value: 'filtered', label: `当前筛选（${filteredCount} 单）` },
                {
                  value: 'selected',
                  label: `仅勾选（${selectedCount} 单）`,
                  disabled: selectedCount === 0,
                },
              ]}
            />
          </label>
          <label className="flex items-center gap-1.5 text-sm text-fg2">
            格式
            <Picker
              value={format}
              onValueChange={(value) => setFormat(value as 'xlsx' | 'csv')}
              size="sm"
              label="导出格式"
              options={[
                { value: 'xlsx', label: 'Excel（.xlsx）' },
                { value: 'csv', label: 'CSV（.csv）' },
              ]}
            />
          </label>
          <label className="flex items-center gap-1.5 text-sm text-fg2">
            布局
            <Picker
              value={layout}
              onValueChange={(value) => setLayout(value as 'single' | 'multi-sheet')}
              size="sm"
              label="工作表布局"
              disabled={format === 'csv'}
              options={[
                { value: 'single', label: '全部一个表' },
                { value: 'multi-sheet', label: '按平台分 Sheet' },
              ]}
            />
          </label>
        </div>

        <div>
          <div className="mb-1.5 flex items-center justify-between text-xs text-muted">
            <span>导出列（{picked.length} / {columns.length}）</span>
            <div className="flex gap-1">
              <button
                type="button"
                className="cursor-pointer hover:text-fg"
                onClick={() => setPicked(columns.map((column) => column.key))}
              >
                全选
              </button>
              <span aria-hidden>·</span>
              <button
                type="button"
                className="cursor-pointer hover:text-fg"
                onClick={() => setPicked(defaultKeys)}
              >
                恢复核心列
              </button>
            </div>
          </div>
          <div className="grid max-h-64 grid-cols-2 gap-1 overflow-auto rounded-lg border border-line p-2 md:grid-cols-3">
            {columns.map((column) => (
              <label
                key={column.key}
                className={cn(
                  'flex cursor-pointer items-center gap-2 rounded-md px-2 py-1 text-xs',
                  picked.includes(column.key) ? 'bg-accent-soft text-accent-strong' : 'text-fg2 hover:bg-hover',
                )}
              >
                <Checkbox
                  type="checkbox"
                  checked={picked.includes(column.key)}
                  onChange={() => toggle(column.key)}
                />
                <span className="truncate">{column.header}</span>
              </label>
            ))}
          </div>
        </div>

        <p className="text-xs text-muted">
          商品只导出名称，不导出图片与链接；金额与时间按平台原始值写成文本。
        </p>
      </div>
    </Dialog>
  );
}
