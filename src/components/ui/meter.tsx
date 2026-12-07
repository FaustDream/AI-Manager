// 额度进度条：WorkBuddy 与 ZCode 共用同一套表达。
//
// 语义固定为「剩余」：数值越小条越短，用完就是一条空槽。两处都按剩余百分比传值，
// 不再各自决定「画已用还是画剩余」。
//
// 视觉也统一：不区分 sm/md 两档高度——同一套组件在两个页面上必须是同一种条，
// 否则看起来像两个功能。`size` 仅为兼容既有调用点保留，不再改变外观。
//
// 动效（见 index.css 的 .meter 段）：首次从 0 展开、数值变化平滑过渡、
// 一道低对比的流光持续扫过填充段，快用完时右端轻呼吸。
// 流动只动高光、不动长度，减少动效偏好下整体关闭。
import type { CSSProperties } from 'react';
import { cn } from './button';

export type MeterTone = 'ok' | 'warn' | 'bad';

export function Meter({
  value,
  tone = 'ok',
  size: _size = 'sm',
  label,
  className,
}: {
  /** 剩余百分比 0–100；null 表示没有读数，不画条 */
  value: number | null;
  tone?: MeterTone;
  /** 兼容旧调用的占位参数；两档视觉已统一，不再改变高度 */
  size?: 'sm' | 'md';
  /** 读屏名：说清这是谁的额度 */
  label: string;
  className?: string;
}) {
  if (value === null) return null;
  const left = Math.max(0, Math.min(100, value));
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(left)}
      aria-valuetext={`剩余 ${Math.round(left)}%`}
      data-tone={tone}
      className={cn(
        // 两处统一 10px：比原先 WorkBuddy 的 6px 更有存在感，又不到 ZCode 原来 14px 的笨重
        'meter relative h-2.5 w-full overflow-hidden rounded-full bg-line',
        className,
      )}
      style={{ '--meter-value': `${left}%` } as CSSProperties}
    >
      <div className="meter-fill" />
    </div>
  );
}
