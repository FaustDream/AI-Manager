// 登录弹窗：二维码 / 有头窗口两种形态，状态全部来自后端 `orders:login` 事件。
//
// 二维码只走事件、不落盘；关闭弹窗不等于取消登录（用户可能想边看列表边等扫码）。

import { useEffect, useRef } from 'react';
import { Button, Dialog, Notice, Tag } from '@/components/ui';
import type { LoginStatus, PlatformInfo } from '@/lib/types';
import { loginHint } from './login-hint';

const STATE_TEXT: Record<string, string> = {
  idle: '点「开始登录」获取二维码。',
  starting: '正在准备登录…',
  waiting: '等待扫码',
  scanned: '已扫描，请在手机上确认登录',
  success: '登录成功，正在关闭…',
  expired: '二维码已过期',
  failed: '登录失败',
  cancelled: '已取消登录。',
};

export function LoginDialog({
  platform,
  status,
  onStart,
  onCancel,
  onClose,
}: {
  platform: PlatformInfo | null;
  status: LoginStatus | undefined;
  onStart: () => void;
  onCancel: () => void;
  onClose: () => void;
}) {
  // 登录成功必须关弹窗：success 可能来自 SSE，也可能只落在命令返回值里，
  // 只在接收 SSE 的地方关会漏。放在早退之前，保证 hook 调用顺序稳定。
  // onClose 是调用方的内联函数，每次 render 都是新引用，不进依赖数组——
  // 否则 success 期间任何重渲染都会重复触发关闭。
  const stateForClose = status?.state;
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (stateForClose === 'success') closeRef.current();
  }, [stateForClose]);

  if (!platform) return null;
  const state = status?.state ?? 'idle';
  const busy = state === 'starting' || state === 'waiting' || state === 'scanned';
  // 失败/过期：把后端 message 归类成「原因 + 下一步」，避免只显示一句「登录失败」。
  const isFailure = state === 'failed' || state === 'expired';
  const hint = isFailure ? loginHint(status?.message, state) : null;
  return (
    <Dialog
      open
      title={`登录${platform.name}`}
      subtitle="登录态只保存在本机的浏览器会话目录，不上传。"
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            关闭
          </Button>
          {busy ? (
            <Button variant="danger" onClick={onCancel}>
              取消登录
            </Button>
          ) : (
            <Button variant="primary" onClick={onStart}>
              {state === 'idle'
                ? '开始登录'
                : isFailure
                  ? '重试'
                  : '重新获取二维码'}
            </Button>
          )}
        </>
      }
    >
      <div className="flex flex-col items-center gap-3 py-2">
        {status?.qrImage ? (
          <img
            src={status.qrImage}
            alt={`${platform.name}登录二维码`}
            className="h-64 w-64 max-w-full rounded-lg border border-line bg-white object-contain p-2"
          />
        ) : (
          <div className="flex h-48 w-48 items-center justify-center rounded-lg border border-dashed border-line bg-sunken text-center text-xs text-muted">
            {isFailure ? '登录未完成' : '二维码准备中…'}
          </div>
        )}
        <div className="flex items-center gap-2">
          <Tag
            tone={
              state === 'success'
                ? 'ok'
                : state === 'failed' || state === 'expired'
                  ? 'bad'
                  : state === 'scanned'
                    ? 'warn'
                    : 'muted'
            }
          >
            {STATE_TEXT[state] ?? state}
          </Tag>
        </div>
        {isFailure && hint ? (
          <Notice tone="bad">
            <div className="flex flex-col gap-1">
              <span className="font-medium">{hint.title}</span>
              <span>{hint.action}</span>
              {status?.message ? (
                <span className="text-xs text-muted">{status.message}</span>
              ) : null}
            </div>
          </Notice>
        ) : null}
        {state === 'waiting' && !status?.qrImage ? (
          <p className="text-center text-xs text-muted">
            请在手机上扫码；登录成功后弹窗会自动关闭。
          </p>
        ) : null}
      </div>
    </Dialog>
  );
}
