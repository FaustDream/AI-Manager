// 自动领取的后半段可能落在任何页面：后端到点后推 `zcode:captcha`，要界面完成一次安全验证。
//
// 账号中心挂着时由 ZcodeGroup 接手（它验证完还要刷新活动面板）；用户停在别的页面时
// 由这里兜底弹验证码，否则这次请求会一直等到过期，「到点自动领取」等于没开。
// 分组在请求处理完之前被卸载时，也会把剩下的请求交还到这里。
// 这里挂在全局 Provider 下、与 EventBridges 并列，整个应用只挂一次。
import { lazy, Suspense, useEffect, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { toast } from '@/components/ui';
import { listen } from '@/lib/events';
import type { ZcodeCaptchaRequest } from '@/lib/types';
import type { ZcodeCaptchaResult, ZcodeCaptchaTarget } from './ZcodeCaptchaDialog';
import { captchaTargetOf, claimResultText } from './zcode-format';

// 验证码组件按需加载：绝大多数会话用不到它，不必让每个页面都带着这段代码
const ZcodeCaptchaDialog = lazy(() =>
  import('./ZcodeCaptchaDialog').then((module) => ({ default: module.ZcodeCaptchaDialog })),
);

/** 账号中心的 ZCode 分组挂载期间登记的处理函数：有它在，验证请求就交给分组（它验证完还要刷新活动面板）。 */
let groupHandler: ((target: ZcodeCaptchaTarget) => void) | null = null;

/** 账号中心的 ZCode 分组挂载期间登记处理函数：请求交给它；返回取消登记函数。 */
export function setCaptchaHandler(handler: (target: ZcodeCaptchaTarget) => void): () => void {
  groupHandler = handler;
  return () => {
    if (groupHandler === handler) groupHandler = null;
  };
}

let bridgeEnqueue: ((target: ZcodeCaptchaTarget) => void) | null = null;

/**
 * 分组卸载时把还没处理的请求交还这里。兜底组件没挂上（理论上不会）就丢弃：
 * 过了截止时刻后端也不再接受，留着没有意义。
 */
export function returnCaptcha(target: ZcodeCaptchaTarget): void {
  bridgeEnqueue?.(target);
}

/** 与 ZcodeGroup 同一取舍：先等全局事件桥的 `zcode:claim` 提示，等不到再自己报，保证结果一定有人提示。 */
const AUTO_RESULT_WAIT_MS = 1_500;

type QueuedCaptcha = ZcodeCaptchaTarget & { key: number };

export function ZcodeCaptchaBridge() {
  const qc = useQueryClient();
  const [queue, setQueue] = useState<QueuedCaptcha[]>([]);
  const seq = useRef(0);
  // 等待全局提示的自动领取结果提示；0 = 没有在等
  const autoResultToast = useRef(0);

  useEffect(() => {
    let alive = true;
    bridgeEnqueue = (target) => {
      setQueue((list) => [...list, { ...target, key: ++seq.current }]);
    };
    const unbinds = [
      listen<ZcodeCaptchaRequest>('zcode:captcha', (e) => {
        if (!alive) return;
        const target = captchaTargetOf(e.payload);
        if (!target) return;
        if (groupHandler) {
          groupHandler(target);
          return;
        }
        setQueue((list) => [...list, { ...target, key: ++seq.current }]);
        toast(`ZCode 自动领取「${target.accountName}」需要完成安全验证`);
      }),
      // 自动领取的汇总结果全局事件桥已经弹过提示：这里只接住延迟提示的去重
      listen<string>('zcode:claim', () => {
        if (alive) window.clearTimeout(autoResultToast.current);
      }),
    ];
    return () => {
      alive = false;
      bridgeEnqueue = null;
      window.clearTimeout(autoResultToast.current);
      unbinds.forEach((p) => p.then((fn) => fn()).catch(() => {}));
    };
  }, []);

  const current = queue[0] ?? null;
  const onDone = (item: QueuedCaptcha, result: ZcodeCaptchaResult) => {
    setQueue((list) => list.filter((one) => one.key !== item.key));
    if (result.kind !== 'claimed') return;
    void qc.invalidateQueries({ queryKey: ['accounts'] });
    const text = claimResultText(result.outcome, item.accountName);
    window.clearTimeout(autoResultToast.current);
    autoResultToast.current = window.setTimeout(() => {
      autoResultToast.current = 0;
      toast(`ZCode 自动领取：${text}`);
    }, AUTO_RESULT_WAIT_MS);
  };

  // 每换一个请求换一次 key：SDK 绑定的必须是这次新挂载的节点
  return current ? (
    <Suspense fallback={null}>
      <ZcodeCaptchaDialog
        key={current.key}
        request={current}
        onDone={(result) => onDone(current, result)}
      />
    </Suspense>
  ) : null;
}
