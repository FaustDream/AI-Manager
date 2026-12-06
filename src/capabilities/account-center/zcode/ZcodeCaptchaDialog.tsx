// ZCode 活动领取前的安全验证（阿里云验证码 2.0）。
//
// 流程移植自 zcode-switch 的 captcha.js（MIT）：取验证配置 → 动态加载 SDK → 先走无感验证，
// 风控时露出按钮让用户点开 SDK 的弹窗 → 拿到 captchaVerifyParam 后带着它提交领取。
// SDK 是按需插入的 <script>，不是 npm 依赖；它在 window 上的全局只在本文件做最小声明。
import { useCallback, useEffect, useRef, useState } from 'react';
import { Button, cn, Dialog, Tag, toast } from '@/components/ui';
import { errMsg, queryCmd, runCmd } from '@/lib/cmd';
import { errText } from '@/lib/ipc';
import type { ClaimOutcome, ZcodeCaptchaConfig } from '@/lib/types';
import { fmtRemaining, type ZcodeCaptchaTarget } from './zcode-format';

declare global {
  interface Window {
    /** 阿里云验证码 2.0 SDK 的入口；脚本按需加载后才存在 */
    initAliyunCaptcha?: (options: AliyunCaptchaOptions) => void;
    /** 参考实现在 init 前写入的全局配置，SDK 从这里取 region / prefix */
    AliyunCaptchaConfig?: { region?: string; prefix?: string };
  }
}

/** 验证实例：只声明用到的方法。 */
interface AliyunCaptchaInstance {
  /** 无感验证入口；没有这个方法的 SDK 版本直接走人工验证 */
  startTracelessVerification?: () => void;
}

interface AliyunCaptchaOptions {
  SceneId: string;
  prefix: string;
  mode: 'popup';
  element: string;
  button: string;
  language: string;
  region?: string;
  getInstance: (instance: AliyunCaptchaInstance) => void;
  /** SDK 的 2.0 接口：验证通过后回调，返回值告诉 SDK 这次验证算不算数 */
  captchaVerifyCallback?: (output: unknown) => Promise<{ captchaResult: boolean; bizResult: boolean }>;
  /** 参考实现接的另一组回调。两套都挂上：SDK 是哪个版本都能走到提交，重复触发靠去重挡住 */
  success?: (param: unknown) => void;
  fail?: (info: unknown) => void;
  onError?: (info: unknown) => void;
  showErrorTip?: boolean;
}

const SDK_URL = 'https://o.alicdn.com/captcha-frontend/aliyunCaptcha/AliyunCaptcha.js';
/** 无感验证通常 2–3 秒；超过这个时长还没结果，就按需要人工验证处理。 */
const TRACELESS_TIMEOUT_MS = 8_000;

let sdkLoading: Promise<void> | null = null;

/** 加载 SDK。模块级去重：弹窗开了又关、关了又开，同一个 script 不重复插入；失败才允许下次重试。 */
function loadSdk(): Promise<void> {
  if (typeof window.initAliyunCaptcha === 'function') return Promise.resolve();
  if (sdkLoading) return sdkLoading;
  sdkLoading = new Promise<void>((resolve, reject) => {
    const script = document.createElement('script');
    script.src = SDK_URL;
    script.async = true;
    script.onload = () => {
      // onload 只说明脚本下载完了；能不能用还得看入口函数在不在
      if (typeof window.initAliyunCaptcha === 'function') resolve();
      else reject(new Error('AliyunCaptcha.js loaded without initAliyunCaptcha'));
    };
    script.onerror = () => {
      script.remove();
      reject(new Error('AliyunCaptcha.js failed to load'));
    };
    document.head.appendChild(script);
  }).catch((error: unknown) => {
    sdkLoading = null;
    throw error;
  });
  return sdkLoading;
}

/** 风控返回的原因只用来给人看一眼：截短，不让一段 JSON 把弹窗撑满。 */
function describe(why: unknown): string {
  if (why === null || why === undefined || why === '') return '';
  let text = typeof why === 'string' ? why : '';
  if (!text) {
    try {
      text = JSON.stringify(why) ?? String(why);
    } catch {
      text = String(why);
    }
  }
  return text.length > 160 ? `${text.slice(0, 160)}…` : text;
}

export type { ZcodeCaptchaTarget };

export type ZcodeCaptchaResult =
  | { kind: 'claimed'; outcome: ClaimOutcome }
  /** 验证没能完成（配置 / 组件 / 领取请求任一环节失败），原因已留在弹窗里给用户看过 */
  | { kind: 'failed' }
  | { kind: 'expired' }
  | { kind: 'cancelled' };

type Phase = 'config' | 'sdk' | 'traceless' | 'interactive' | 'popup' | 'submitting' | 'error';

const PHASE: Record<Phase, { title: string; note: string; dot: string }> = {
  config: { title: '正在准备安全验证…', note: '', dot: 'bg-accent animate-pulse' },
  sdk: { title: '正在加载验证组件…', note: '', dot: 'bg-accent animate-pulse' },
  traceless: {
    title: '正在无感验证…',
    note: '通常 2–3 秒自动通过；需要人工验证时会出现按钮。',
    dot: 'bg-accent animate-pulse',
  },
  interactive: {
    title: '需要人工验证',
    note: '点下方按钮，在弹出的验证窗里完成验证。',
    dot: 'bg-warn',
  },
  popup: { title: '请在弹出的验证窗里完成验证…', note: '', dot: 'bg-warn' },
  submitting: { title: '验证通过，正在领取…', note: '', dot: 'bg-accent animate-pulse' },
  error: { title: '安全验证没能完成', note: '', dot: 'bg-bad' },
};

let dialogSeq = 0;

export function ZcodeCaptchaDialog({
  request,
  onDone,
}: {
  /** 要完成验证的领取请求；null = 关闭。每换一个请求请换 key（或先置 null 再给新值），让 SDK 绑定到新节点 */
  request: ZcodeCaptchaTarget | null;
  /** 收尾回调：领取成功 / 失败 / 过期 / 取消各只走一次，由它把 request 置空 */
  onDone: (result: ZcodeCaptchaResult) => void;
}) {
  // SDK 按选择器找元素并绑定点击，而弹窗每次打开都是新节点：用自增 id，不让它认到上一次已卸载的节点
  const [ids] = useState(() => {
    const seq = ++dialogSeq;
    return { holder: `zcode-captcha-holder-${seq}`, button: `zcode-captcha-button-${seq}` };
  });
  const [phase, setPhase] = useState<Phase>('config');
  const [detail, setDetail] = useState('');
  const [now, setNow] = useState(() => Date.now());

  const finished = useRef(false);
  // 同一次验证会被两套回调各报一次：只提交第一份参数
  const submitted = useRef(false);
  const region = useRef<string | null>(null);
  const settled = useRef<'failed' | null>(null);
  // 流程里的异步回调只挂一次：读 ref 拿到的一直是调用方最新传入的那个
  const onDoneRef = useRef(onDone);
  onDoneRef.current = onDone;

  const finish = useCallback((result: ZcodeCaptchaResult) => {
    if (finished.current) return;
    finished.current = true;
    onDoneRef.current(result);
  }, []);

  // 倒计时是界面计时，每秒一次；截止时刻由后端给定，不是前端在轮询业务状态
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    if (!request?.expiresAt || finished.current) return;
    // 领取请求已经发出去就不再按超时处理：结果马上会回来
    if (phase === 'submitting') return;
    if (now >= request.expiresAt) {
      toast('安全验证超时，这次领取没有完成');
      finish({ kind: 'expired' });
    }
  }, [now, phase, request, finish]);

  useEffect(() => {
    if (!request) return;
    const target = request;
    let disposed = false;
    let tracelessTimer = 0;

    const fail = (text: string) => {
      if (disposed) return;
      window.clearTimeout(tracelessTimer);
      settled.current = 'failed';
      setDetail(text);
      setPhase('error');
    };

    /** 提交领取。返回值回给 SDK：这份验证参数业务侧有没有接受。 */
    const submit = async (raw: unknown): Promise<{ captchaResult: boolean; bizResult: boolean }> => {
      const param =
        typeof raw === 'string'
          ? raw
          : (raw as { captchaVerifyParam?: unknown } | null)?.captchaVerifyParam;
      if (disposed || finished.current || submitted.current || typeof param !== 'string' || !param.trim()) {
        return { captchaResult: false, bizResult: false };
      }
      submitted.current = true;
      window.clearTimeout(tracelessTimer);
      setDetail('');
      setPhase('submitting');
      let failure = '';
      const outcome = await runCmd(
        'zcode_claim_run',
        {
          iid: target.iid,
          planId: target.planId,
          captchaParam: param,
          captchaRegion: region.current ?? undefined,
          auto: target.auto,
        },
        // 错误留在弹窗里给用户看，不再另弹一条提示
        { onError: (e) => { failure = errMsg(e); } },
      );
      if (!disposed) {
        if (outcome) finish({ kind: 'claimed', outcome });
        else fail(failure || '领取请求失败');
      }
      // 参数已被业务侧消费：无论领取成没成，都不让 SDK 再拿同一份参数重验一遍
      return { captchaResult: true, bizResult: !!outcome };
    };

    const interactive = (why?: unknown) => {
      if (disposed || submitted.current) return;
      window.clearTimeout(tracelessTimer);
      setDetail(describe(why));
      setPhase('interactive');
    };

    // 看门狗：无感验证通常几秒内出结果。SDK 加载了却迟迟不回调（初始化卡住、网络抖动）时
    // 不能让人一直对着「正在无感验证…」，到点就转人工验证
    const watch = () => {
      window.clearTimeout(tracelessTimer);
      tracelessTimer = window.setTimeout(() => interactive(), TRACELESS_TIMEOUT_MS);
    };

    void (async () => {
      let config: ZcodeCaptchaConfig;
      try {
        config = await queryCmd('zcode_captcha_config');
      } catch (e) {
        fail(errText(e));
        return;
      }
      if (disposed) return;
      if (!config.enabled || !config.scene_id) {
        fail('验证配置不可用：活动可能已结束，刷新可领套餐后重试。');
        return;
      }
      region.current = config.region || null;

      setPhase('sdk');
      try {
        await loadSdk();
      } catch {
        fail('验证码组件加载失败，请检查网络后重试。');
        return;
      }
      if (disposed) return;

      window.AliyunCaptchaConfig = { region: config.region, prefix: config.prefix };
      setPhase('traceless');
      try {
        window.initAliyunCaptcha?.({
          SceneId: config.scene_id,
          prefix: config.prefix,
          mode: 'popup',
          element: `#${ids.holder}`,
          button: `#${ids.button}`,
          language: 'cn',
          region: config.region || undefined,
          showErrorTip: false,
          getInstance: (instance) => {
            if (disposed) return;
            if (typeof instance?.startTracelessVerification === 'function') {
              instance.startTracelessVerification();
            } else {
              interactive();
              return;
            }
          },
          captchaVerifyCallback: (output) => submit(output),
          success: (param) => {
            void submit(param);
          },
          fail: (info) => interactive(info),
          onError: (info) => interactive(info),
        });
        watch();
      } catch (e) {
        fail(`验证码初始化失败：${errText(e)}`);
      }
    })();

    return () => {
      disposed = true;
      window.clearTimeout(tracelessTimer);
    };
  }, [request, ids, finish]);

  const close = () => {
    // 领取请求在途时关掉弹窗会丢掉结果：等它回来（成功会自动关）
    if (finished.current || phase === 'submitting') return;
    finish({ kind: settled.current === 'failed' ? 'failed' : 'cancelled' });
  };

  const view = PHASE[phase];
  const remaining = request?.expiresAt ? fmtRemaining(request.expiresAt, now) : '';
  const needRoom = phase === 'interactive' || phase === 'popup';

  return (
    <Dialog
      open={!!request}
      title="安全验证"
      // 加宽：SDK 的弹层画在弹窗内部，默认的 420px 容不下它的验证窗
      wide
      subtitle={
        request ? (
          <>
            为「{request.accountName}」领取「{request.planName}」
          </>
        ) : undefined
      }
      onClose={close}
      footer={
        <Button variant="ghost" onClick={close} disabled={phase === 'submitting'}>
          {phase === 'error' ? '关闭' : '取消'}
        </Button>
      }
    >
      {request && (
        <div className="flex flex-col items-center gap-3">
          <p aria-live="polite" className="flex items-center gap-2 text-sm text-fg">
            <span aria-hidden className={cn('h-2 w-2 shrink-0 rounded-full', view.dot)} />
            {view.title}
            {request.auto && <Tag tone="muted">自动领取</Tag>}
          </p>
          {view.note && <p className="text-center text-xs text-muted">{view.note}</p>}
          {detail && (
            <p className="max-w-[320px] whitespace-pre-wrap break-all text-center text-xs text-muted">
              {detail}
            </p>
          )}
          {remaining && <p className="text-xs tabular-nums text-muted">剩余 {remaining}</p>}
          {/* SDK 的弹层渲染在这个容器里；人工验证时留出高度，免得弹层被弹窗裁掉 */}
          <div id={ids.holder} className={cn('relative w-full', needRoom ? 'min-h-[320px]' : 'min-h-16')} />
          {/* SDK 在 init 时就按选择器给这个按钮绑点击，所以它必须先于 init 存在；只在人工验证时露出 */}
          <Button
            id={ids.button}
            variant="primary"
            hidden={!needRoom}
            disabled={phase === 'popup'}
            onClick={() => {
              setDetail('');
              setPhase('popup');
            }}
          >
            点击完成验证
          </Button>
          <p className="text-center text-xs text-muted">验证由阿里云提供，与 ZCode 客户端同款流程</p>
        </div>
      )}
    </Dialog>
  );
}
