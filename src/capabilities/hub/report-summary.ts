// hub 的操作结果通知文案：只说结果，失败才列清单。
// 批量部署会产生「条目 × 目标」条步骤（44 技能 × 8 软件 = 352 行），
// 逐条塞进 toast 会把人淹没；用户要的只是「是否成功」和「谁失败了」。
import type { Step } from '@/lib/types';

export interface ReportSummaryOptions {
  /** 全部成功时的文案，默认「部署成功」。 */
  success?: string;
  /** 有失败时的动作词，拼成「{action}完成，N 项失败：…」，默认「部署」。 */
  action?: string;
  /** 没有任何步骤时的兜底文案，默认「没有可写的软件」。 */
  empty?: string;
  /** 失败清单最多列几类（按目标 + 原因去重），默认 3。 */
  limit?: number;
}

function failureLabel(step: Step): string {
  const conflict = step.conflict ? '（同名条目非本工具写入，未覆盖）' : '';
  return `${step.target}：${step.message}${conflict}`;
}

/**
 * 把部署 / 写入报告压成一条短通知：
 * - 全绿只回一句话，不逐条列「已写入 / 已是最新」；
 * - 有失败才列清单，按目标 + 原因去重，超过 limit 用「等 N 类」收口；
 * - 空报告由调用方指定兜底（删除场景没有平台副本也算成功）。
 */
export function reportSummary(steps: Step[], options: ReportSummaryOptions = {}): string {
  const {
    success = '部署成功',
    action = '部署',
    empty = '没有可写的软件',
    limit = 3,
  } = options;

  if (steps.length === 0) return empty;

  const failed = steps.filter((s) => !s.ok);
  if (failed.length === 0) return success;

  const labels = [...new Set(failed.map(failureLabel))];
  const shown = labels.slice(0, limit).join('；');
  const more = labels.length > limit ? `；等 ${labels.length} 类` : '';
  return `${action}完成，${failed.length} 项失败：${shown}${more}`;
}
