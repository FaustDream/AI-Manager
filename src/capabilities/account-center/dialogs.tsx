// 卡片动作要用到的弹窗：ZCode 领取活动。
//
// 从详情页搬出来的：详情只读，凡是「会写库 / 会打接口」的动作都挂在卡片上，
// 弹窗跟着动作走，状态也由弹窗自己管——页面只负责决定「现在对哪个账号弹哪个窗」。
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Button } from '@/components/ui/button';
import { Dialog } from '@/components/ui/dialog';
import { Tag } from '@/components/ui';
import { toast } from '@/components/ui/toast';
import { queryCmd, runCmd, useBusy } from '@/lib/cmd';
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

/** ZCode 活动领取：领取会开浏览器过验证码，所以只在用户点了才拉列表、点了才提交。 */
export function ClaimPlansDialog({
  target,
  onClose,
  onClaimed,
}: {
  target: AccountView | null;
  onClose: () => void;
  /** 平台流程逐号推进：领取成功与用户取消必须走不同回调 */
  onClaimed?: () => void;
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
      toast(`领取成功：${r.name || name}`);
      refresh(target.iid);
      if (onClaimed) onClaimed();
      else onClose();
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
