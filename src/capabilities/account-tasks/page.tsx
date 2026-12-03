// 账号任务：只留定时任务与内置任务。
// 「平台 → 账号」的任务开关表整张搬到账号配置页，和账号运行参数同页；
// 这里保留定时任务，因此从任务卡片上点「定时任务」仍能落到这一页。
import { ScheduleCard } from '@/capabilities/settings/page';

export default function AccountTasksPage() {
  return (
    <div id="account-task-schedule" className="flex flex-col gap-3 scroll-mt-6">
      <ScheduleCard />
    </div>
  );
}
