// 账号中心版式槽位：主题只决定骨架如何摆放，不决定数据怎么取。
// 三个槽位对应当前真实的页面结构；账目/统计与摘要条均不设槽。
import type { ComponentType, ReactNode } from 'react';

export interface AccountCenterSlots {
  /** 页头：标题 + 说明 + 该模块的主操作区 */
  header: ReactNode;
  /** 动作 + 筛选 */
  toolbar: ReactNode;
  /** 账号列表 / 空态 / 错误态 / 内嵌模块 */
  content: ReactNode;
  /** 模块切换入口 */
  moduleNav: ReactNode;
}

export type AccountLayout = ComponentType<{ slots: AccountCenterSlots }>;
