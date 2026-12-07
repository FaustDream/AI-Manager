// 「添加账号」的登录等待：登录窗口由后端打开并轮询，这里只负责等结果、给倒计时、可取消。
// 结果走 SSE `zcode:login`；倒计时是界面计时（每秒一次 setInterval），不是业务轮询。
//
// 等待与取消拆成两个部件：ZCode 分组的进度弹窗和顶栏「添加账号」弹窗共用同一套，
// 两处的收尾口径（新增 / 已存在 / 失败 / 超时 / 取消各只走一次）才不会各写一份。
import { useCallback, useEffect, useRef, useState } from 'react';
import { Button, Dialog, toast } from '@/components/ui';
import { runCmd } from '@/lib/cmd';
import { errText } from '@/lib/ipc';
import { listen } from '@/lib/events';
import type { ZcodeAccountResult, ZcodeLoginStart } from '@/lib/types';
import { fmtRemaining } from './zcode-format';

export type ZcodeLoginResult =
  /** 新增了一条账号 */
  | { kind: 'added'; iid: string | null }
  /** 这个登录已在账号库里：本次只更新了凭据，没有新增条目 */
  | { kind: 'duplicate'; iid: string | null }
  | { kind: 'failed'; message: string }
  | { kind: 'expired' }
  | { kind: 'cancelled' };

/** 本地倒计时比后端慢一点才算超时：给后端的超时事件留出先到的机会，用户看到的是它给的原文。 */
const EXPIRY_GRACE_MS = 1_500;

/** 登录进行中：等后端的结果事件、到点收尾，并画出倒计时。`start` 为 null 时什么都不画。 */
export function ZcodeLoginProgress({
  start,
  onDone,
}: {
  /** `zcode_login_start` 的返回；null = 没有进行中的登录 */
  start: ZcodeLoginStart | null;
  /** 登录流程收尾（新增 / 已存在 / 失败 / 超时 / 取消各只走一次） */
  onDone: (result: ZcodeLoginResult) => void;
}) {
  const [now, setNow] = useState(() => Date.now());
  const finished = useRef(false);
  // 监听器只订阅一次：回调读 ref，拿到的一直是调用方最新传入的那个
  const onDoneRef = useRef(onDone);
  onDoneRef.current = onDone;

  const finish = useCallback((result: ZcodeLoginResult) => {
    if (finished.current) return;
    finished.current = true;
    onDoneRef.current(result);
  }, []);

  // 换了一次新的登录尝试，重新放开收尾
  useEffect(() => {
    finished.current = false;
  }, [start]);

  useEffect(() => {
    if (!start) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [start]);

  // 登录是后台任务：完成 / 失败 / 重复都由后端推 zcode:login
  useEffect(() => {
    if (!start) return;
    let alive = true;
    const un = listen<ZcodeAccountResult>('zcode:login', (e) => {
      if (!alive) return;
      const result = e.payload;
      if (!result || typeof result !== 'object') return;
      const name = result.name || '该账号';
      if (!result.ok) {
        toast(`添加账号失败：${result.message || '未知原因'}`);
        finish({ kind: 'failed', message: result.message });
      } else if (result.duplicate) {
        // 同一个号不需要重复添加；不提示的话用户会以为列表没刷出来
        toast(`这个登录已在账号库中：「${name}」（已更新它的凭据，没有新增条目）`);
        finish({ kind: 'duplicate', iid: result.iid });
      } else {
        toast(`已添加「${name}」，需要时在 ZCode 账号库里切换`);
        finish({ kind: 'added', iid: result.iid });
      }
    });
    return () => {
      alive = false;
      void un.then((fn) => fn()).catch(() => {});
    };
  }, [start, finish]);

  // 到点还没结果：收起并说明，别让人对着一个不再会变的倒计时等下去
  useEffect(() => {
    if (!start || finished.current) return;
    if (now >= start.expires_at + EXPIRY_GRACE_MS) {
      toast('登录超时，没有完成添加；可以重新点添加账号的按钮');
      finish({ kind: 'expired' });
    }
  }, [now, start, finish]);

  if (!start) return null;
  const remaining = fmtRemaining(start.expires_at, now);

  return (
    <div className="flex flex-col gap-3">
      <p className="text-sm text-fg">已打开登录窗口，请在该窗口里完成登录。</p>
      <p className="text-xs text-muted">
        登录方式：{start.label}
        {start.via_proxy ? '（这个登录窗口走了代理）' : ''}
      </p>
      {/* 不挂 aria-live：每秒播报一次倒计时只会刷屏 */}
      <p className="text-xs tabular-nums text-muted">
        {remaining ? `剩余 ${remaining}` : '登录窗口已到时限'}
      </p>
    </div>
  );
}

/** 取消进行中的登录。返回 `[正在取消, 取消]`，给弹窗的「取消登录」按钮用。 */
export function useCancelZcodeLogin(onDone: (result: ZcodeLoginResult) => void) {
  const [cancelling, setCancelling] = useState(false);
  // 取消命令成功返回的也是 undefined，成败只能从 onError 里分：取消失败就留在弹窗里——
  // 后端的登录流程还在跑，这时收起弹窗只会让人以为已经取消
  const cancel = useCallback(async () => {
    if (cancelling) return;
    setCancelling(true);
    let failed = false;
    try {
      await runCmd('zcode_login_cancel', undefined, {
        onError: (e) => {
          failed = true;
          toast(`取消登录失败：${errText(e)}`);
        },
      });
      if (!failed) onDone({ kind: 'cancelled' });
    } finally {
      setCancelling(false);
    }
  }, [cancelling, onDone]);
  return [cancelling, cancel] as const;
}

/** ZCode 分组里的进度弹窗。 */
export function ZcodeLoginDialog({
  start,
  onDone,
}: {
  /** `zcode_login_start` 的返回；null = 关闭 */
  start: ZcodeLoginStart | null;
  /** 登录流程收尾，调用方据此收起弹窗并刷新账号列表 */
  onDone: (result: ZcodeLoginResult) => void;
}) {
  const [cancelling, cancel] = useCancelZcodeLogin(onDone);
  const close = () => void cancel();

  return (
    <Dialog
      open={!!start}
      title="添加 ZCode 账号"
      subtitle="登录完成后账号会自动存入账号库，不影响当前正在使用的登录。"
      onClose={close}
      footer={
        <Button variant="ghost" onClick={close} loading={cancelling}>
          取消登录
        </Button>
      }
    >
      <ZcodeLoginProgress start={start} onDone={onDone} />
    </Dialog>
  );
}
