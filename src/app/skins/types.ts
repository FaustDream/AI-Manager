// 账号中心版式槽位：主题只决定骨架如何摆放，不决定数据怎么取。
// 槽位对应当前真实的页面结构；账目/统计与摘要条均不设槽。
// 筛选/排序工具条已移除，页面不再有大标题与说明——任务台直接给账号列表。
import type { ComponentType, ReactNode } from 'react';

export interface AccountCenterSlots {
  /** 页头：该模块的主操作区 */
  header: ReactNode;
  /** 账号列表 / 空态 / 错误态 / 内嵌模块 */
  content: ReactNode;
  /** 模块切换入口 */
  moduleNav: ReactNode;
}

export type AccountLayout = ComponentType<{ slots: AccountCenterSlots }>;
