// 卡片动作要用到的四个弹窗：改名、备注、更新 Token、ZCode 领取活动。
//
// 从详情页搬出来的：详情只读，凡是「会写库 / 会打接口」的动作都挂在卡片上，
// 弹窗跟着动作走，状态也由弹窗自己管——页面只负责决定「现在对哪个账号弹哪个窗」。
import { useEffect, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { Input, Textarea } from '@/components/ui/form';
import { Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
import { fmtDay } from '@/lib/format';
import { errText } from '@/lib/ipc';
import type { AccountView, ClaimPlan } from '@/lib/types';

/** 保存成功后统一让列表与详情重取：改的是账号库，两个视图都受影响。 */
function useRefreshAccount() {
  const qc = useQueryClient();
  return (iid: string) => {
    qc.invalidateQueries({ queryKey: ['accounts'] });
    qc.invalidateQueries({ queryKey: ['detail', iid] });
  };
}

export function AliasDialog({
  target,
  onClose,
}: {
  target: AccountView | null;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState('');
  const { busy, run } = useBusy();
  const refresh = useRefreshAccount();

  useEffect(() => {
    if (target) setDraft(target.alias ?? '');
  }, [target]);

  const save = () =>
    run('alias', async () => {
      if (!target) return;
      const saved = await runCmd('account_set_alias', { iid: target.iid, alias: draft });
      if (saved === undefined) return;
      onClose();
      toast(saved ? `别名已保存：${saved}` : '已恢复平台昵称');
      refresh(target.iid);
    });

  return (
    <Dialog
      open={!!target}
      title="设置账号别名"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" onClick={save} loading={busy === 'alias'}>
            保存
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2">
        <label className="flex flex-col gap-1.5">
          <span className="text-xs text-muted">显示名</span>
          <Input
            value={draft}
            maxLength={40}
            placeholder={target?.name}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void save();
            }}
          />
        </label>
        <p className="text-xs text-muted">
          只存在本机账号库，不写客户端，也不会在重扫时被平台昵称覆盖。留空即恢复平台昵称。
        </p>
      </div>
    </Dialog>
  );
}

export function NoteDialog({
  target,
  onClose,
}: {
  target: AccountView | null;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState('');
  const { busy, run } = useBusy();
  const refresh = useRefreshAccount();

  useEffect(() => {
    if (target) setDraft(target.note ?? '');
  }, [target]);

  const save = () =>
    run('note', async () => {
      if (!target) return;
      const saved = await runCmd('account_set_note', { iid: target.iid, note: draft });
      if (saved === undefined) return;
      onClose();
      toast(saved ? '备注已保存' : '备注已清空');
      refresh(target.iid);
    });

  return (
    <Dialog
      open={!!target}
      title="账号备注"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button variant="primary" onClick={save} loading={busy === 'note'}>
            保存
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2">
        <Textarea
          value={draft}
          maxLength={200}
          placeholder="例如：这个号只在公司电脑用；停用是因为额度给同事了"
          onChange={(e) => setDraft(e.target.value)}
        />
        <p className="text-xs text-muted">最多 200 字，只存本机。留空即清空。</p>
      </div>
    </Dialog>
  );
}

export function TokenDialog({
  target,
  onClose,
}: {
  target: AccountView | null;
  onClose: () => void;
}) {
  const qc = useQueryClient();
  const [token, setToken] = useState('');
  const [expiry, setExpiry] = useState('');
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const refresh = useRefreshAccount();

  useEffect(() => {
    if (!target) return;
    setToken('');
    setExpiry('');
    setError(null);
  }, [target]);

  // 后端会按平台规整粘贴内容、拒绝明显不是令牌的输入，并把失败原因原样回给弹窗——
  // 失败时不关窗，用户手里的令牌不用重新复制一遍。
  const save = () =>
    run('token', async () => {
      if (!target) return;
      setError(null);
      const trimmed = expiry.trim();
      // 到期日按本地当天结束算：用户填的是「哪一天过期」，不是某个精确时刻
      const at = trimmed ? new Date(`${trimmed}T23:59:59`).getTime() : null;
      const out = await runCmd(
        'account_update_token',
        {
          iid: target.iid,
          token,
          expires_at: at !== null && Number.isFinite(at) ? at : null,
        },
        { onError: (e) => setError(errText(e)) },
      );
      if (out === undefined) return;
      onClose();
      toast(out.expires_at ? `${out.message} · 有效期至 ${fmtDay(out.expires_at)}` : out.message);
      refresh(target.iid);
      void qc.invalidateQueries({ queryKey: ['token-expiry', target.iid] });
    });

  return (
    <Dialog
      open={!!target}
      title="更新 Token"
      subtitle={`只替换「${target?.name ?? ''}」的访问令牌，凭据包里的其他字段（refresh token、设备信息）保持不动`}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>取消</Button>
          <Button
            variant="primary"
            onClick={save}
            loading={busy === 'token'}
            disabled={!!busy || token.trim().length === 0}
          >
            保存并生效
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <label className="flex flex-col gap-1.5">
          <span className="text-xs text-muted">新 Token</span>
          <Textarea
            value={token}
            autoFocus
            rows={3}
            spellCheck={false}
            className="font-mono text-xs"
            placeholder="粘贴令牌本身；带 Bearer 前缀也能识别"
            onChange={(e) => setToken(e.target.value)}
          />
        </label>
        <label className="flex flex-col gap-1.5">
          <span className="text-xs text-muted">到期日（可选）</span>
          <Input type="date" value={expiry} onChange={(e) => setExpiry(e.target.value)} />
          <span className="text-[11px] text-muted">
            留空时按 Token 自带的 exp 识别；不是 JWT 的令牌建议手动填，否则保留原来的到期时间。
          </span>
        </label>
        {error && <p className="rounded-md bg-bad/10 px-3 py-2 text-xs text-bad">{error}</p>}
        <p className="text-xs text-muted">
          保存后立刻用于后续接口调用与签到，并清掉旧的失败标记。豆包的 Cookie、ima 这类靠
          refresh token 换访问令牌的账号，令牌被平台再次刷新后可能被覆盖——真失效时仍需重新授权。
        </p>
      </div>
    </Dialog>
  );
}

/** ZCode 活动领取：领取会开浏览器过验证码，所以只在用户点了才拉列表、点了才提交。 */
export function ClaimPlansDialog({
  target,
  onClose,
}: {
  target: AccountView | null;
  onClose: () => void;
}) {
  const { busy, run } = useBusy();
  const refresh = useRefreshAccount();

  const plans = useQuery<ClaimPlan[]>({
    queryKey: ['claim-plans', target?.iid],
    queryFn: () => queryCmd('zcode_claim_plans', { iid: target?.iid ?? '' }),
    enabled: !!target,
    retry: false,
    staleTime: 0,
  });

  const claim = (planId: string, name: string) =>
    run(`claim:${planId}`, async () => {
      if (!target) return;
      toast('已打开浏览器，请在页面里完成验证…');
      const r = await runCmd('zcode_claim_run', { iid: target.iid, planId });
      if (r === undefined) return;
      onClose();
      toast(`领取成功：${r.name || name}`);
      refresh(target.iid);
    });

  const list = plans.data ?? [];

  return (
    <Dialog open={!!target} title="可领取的活动" onClose={onClose} wide>
      {plans.isLoading && <p className="text-xs text-muted">正在读取可领取的活动…</p>}
      {plans.isError && <p className="text-xs text-bad">读取失败：{errText(plans.error)}</p>}
      {!plans.isLoading && !plans.isError && list.length === 0 && (
        <p className="text-sm text-muted">当前没有可领取的活动。</p>
      )}
      {list.length > 0 && (
        <div className="flex flex-col gap-2">
          {list.map((plan) => (
            <div key={plan.plan_id} className="rounded-md border border-line p-2 text-sm">
              <div className="flex items-center gap-2">
                <span className="font-semibold">{plan.name || plan.plan_id}</span>
                {plan.campaign && <Tag tone="warn">{plan.campaign.title}</Tag>}
                <span className="flex-1" />
                <Button
                  size="sm"
                  variant="primary"
                  loading={busy === `claim:${plan.plan_id}`}
                  disabled={!!busy}
                  onClick={() => claim(plan.plan_id, plan.name)}
                >
                  领取
                </Button>
              </div>
              {plan.description && <div className="text-xs text-muted">{plan.description}</div>}
              {plan.grants.length > 0 && (
                <div className="mt-1 text-xs">{plan.grants.join('；')}</div>
              )}
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}
