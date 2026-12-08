# 账号中心重构改造文档

> 生成时间：2026-12-08  
> 适用范围：**本轮只改账号中心与技能/MCP 入口**；滴答清单、媒体资料库、媒体下载、订单归集、日志、设置页其他部分都不动。  
> 目的：把已确认的决策逐项落纸，避免改错功能、漏改功能，或把已删除的混乱带回来。

---

## 1. 目标与硬边界

### 1.1 目标

把账号中心从“15 个功能列铺满、平台能力混杂”的状态，收敛成：

- **按平台分组，每组一张卡**；
- 卡内只放该平台真正有用的动作；
- 用户进来不需要在能力矩阵里找功能；
- 所有周期性动作统一由外部定时任务控制，可停用、启用、改时间；
- 技能与 MCP 从账号中心拆出，成为独立一级入口；
- 借鉴“多平台一屏 + 统一签到 + 切换一体化 + provider 适配器”这些成熟做法，但不引入反代、密钥库、OAuth 服务端等无关业务。

### 1.2 硬边界

- **不做反代**。账号管理只做本机账号实用能力，不是 AI 网关。
- 不迁移旧账号数据；账号没了可以重新登录。
- **不删除、不清空 `data/app.db` 或任何运行期数据及其备份**。旧数据原样保留，新版本只是不再依赖它展示核心流程。
- 凭据、Token、Cookie 不进代码、日志、Git、界面。
- 命令仍走 `src/lib/cmd.ts` 单一入口；确认弹窗走统一封装；实时事件走 SSE；表格用共享列定义；可调阈值进 `AppConfig`。
- 本轮不碰：滴答清单、媒体资料库、媒体下载、订单归集、日志页、Dock、设置页其他部分。

---

## 2. 最终功能矩阵

### 2.1 平台 → 保留功能

| 平台 | 签到 | 切换账号 | 积分/用量 | 领取 | 切换 IDE / 插件 | 说明 |
| --- | :---: | :---: | :---: | :---: | :---: | --- |
| WorkBuddy 国内版 | 保留 | 保留 | 保留（辅助） | 保留（猫猫旅行奖励） | 保留 | 核心：签到 + 切换账号 + CodeBuddy 落位；模型用量和积分是辅助但必须保留 |
| WorkBuddy 国际版 | 无 | 保留 | 保留（辅助） | 无 | 无 | 国际版没有签到玩法；模型用量显示保留 |
| ZCode | 无 | 保留 | 保留（额度） | 保留（活动领取） | 无 | 额度型平台；领取保留 |
| Qoder 国内 / 国际版 | 保留 | 无 | 保留 | 无 | 无 | 当前非会员可能没有数据，但功能入口保留，不加额外提示 |
| ima | 保留 | 无 | 保留 | 无 | 无 | 签到与算力查询同源 |
| 豆包 | 无 | 无 | 保留 | 无 | 无 | 只读积分，不切换、不签到 |
| Trae | 保留 | 无 | 保留 | 无 | 无 | 天然单账号，只查积分和签到 |

### 2.2 可见动作收敛

账号中心最终只保留这些**用户可见动作**：

1. 签到
2. 切换账号
3. 积分 / 用量查询
4. 领取（猫猫旅行奖励、ZCode 活动）
5. 切换 IDE
6. 切换插件

顶部只保留两个全局动作：

- 全部签到
- 添加账号

账号卡上**不再出现**：

- 刷新凭据按钮
- 恢复会话按钮
- 会话管理按钮
- 技能与 MCP tab
- 云端校验按钮
- 重新扫描客户端按钮（作为“添加账号”内部步骤存在）
- 15 列功能矩阵

---

## 3. 功能内化决策

| 原功能 | 新处理 | 实现要求 |
| --- | --- | --- |
| 恢复会话 | 并入“切换账号” | 切换成功后自动恢复；不再有独立按钮和 `account_restore_sessions` 前端契约 |
| 恢复失败 | 后台重试 | 不在界面提示用户重试；后台按配置重试，默认 5 次 |
| 凭据刷新 | 后台自动刷新 | 删除按钮；在启动、积分/用量查询前、切换账号前、统一调度器周期校验时触发；失效才提示重新授权 |
| 云端校验 | 内化为后台机制 | 内嵌到积分/用量查询与切换流程；不单独露出 |
| 登录 / 扫描客户端 | 添加账号内部步骤 | 不再作为独立功能列 |
| 会话管理 | 彻底删除 | 前端入口、命令契约、相关展示全部移除；不迁移历史会话 |
| 技能 / MCP | 拆成独立一级入口 | 从账号中心移除 hub tab；复用现有 `hub_*` 命令与页面，不改 hub 后端业务 |
| 猫猫旅行奖励领取 | 归入“领取”动作 | 用户手点入口保留；周期执行交给统一定时任务 |
| ZCode 活动领取 | 归入“领取”动作 | 同上 |
| 模型用量显示 | 保留 | WorkBuddy 国内/国际版必须继续显示模型免费额度 |
| 积分/用量口径 | 明确区分 | 平台账单与本地估算不得混用；界面保留现有口径标识 |

---

## 4. 定时任务外置

所有需要周期性执行的动作，统一纳入现有定时任务调度器，由用户在外层控制启停与时间。

### 4.1 纳入统一调度的动作

| 动作 | 现状 | 本轮处理 |
| --- | --- | --- |
| 统一签到 | 已有定时任务 | 保留，按新功能矩阵收窄执行范围 |
| 积分 / 额度刷新 | 已有定时任务 | 保留；WorkBuddy 模型用量刷新继续走这里 |
| ZCode 活动领取 | 已有定时任务 | 保留，归入“领取”类动作 |
| 猫猫旅行奖励领取 | 已有 `TravelRound` 定时任务（回来 → 领取 → 派出） | 保留并归入“领取”类动作；复用统一调度器，不新增任务类型 |
| 凭据后台周期校验 | 已有 `StatusRound` 与 `TokenRefresh` 定时任务 | 保留；另外在启动、查询、切换时即时触发；不新增任务类型 |
| 技能 / MCP 变更检测 | hub 自身轮询 | 本轮不改 hub 后端轮询；只拆入口 |

### 4.2 纪律

- 不在页面里写 `setInterval` 做业务轮询。
- 不在 provider 适配器里自写循环。
- 新增周期任务必须进统一任务注册表、规则存储与调度循环。
- 用户可在定时任务页停用、启用、改时间。

### 4.3 恢复会话后台重试

恢复会话不是周期任务，是切换动作后的后台重试队列：

| 配置项 | 默认值 | 位置 |
| --- | --- | --- |
| `session_restore_retries` | `5` | `data/config.toml [accounts]` |
| `session_restore_backoff_secs` | `[1,2,4,8,16]` | `data/config.toml [accounts]` |

失败路径：

- 切换账号后自动恢复会话；
- 失败则后台按退避表重试；
- 5 次仍失败只记日志；
- 不再提示用户点“恢复对话”。

---

## 5. 前端改造清单

### 5.1 一级导航与入口

| 文件 | 改动 |
| --- | --- |
| `src/capabilities/hub/manifest.ts` | 确认独立入口存在；`group`、`order`、`title` 按现有导航约定补齐 |
| `src/app/shell/nav-icons.ts` | 确认 hub 独立入口图标存在 |
| `src/capabilities/account-center/page.tsx` | 删除 `hub` tab、移除 `HubPage` lazy import、移除 `hub_snapshot` 预取 |
| `src/capabilities/hub/page.tsx` | 本轮不改业务逻辑，只作为独立一级页面使用 |

### 5.2 账号中心页面结构

| 文件 | 改动 |
| --- | --- |
| `src/capabilities/account-center/page.tsx` | 移除 `usage` / `config` tab；账号页改为按平台分组的卡片列表；顶部只留“全部签到”“添加账号” |
| `src/capabilities/account-center/shell.tsx` | 按新结构改页面壳，不再渲染功能矩阵头 |
| `src/capabilities/account-center/list.tsx` | 平台卡渲染；只显示该平台保留的动作；删除独立恢复按钮、独立刷新凭据按钮、会话管理入口 |
| `src/capabilities/account-center/actions.tsx` | 收窄动作生成：签到、切换账号、领取、IDE/插件切换；删除恢复会话动作 |
| `src/capabilities/account-center/toolbar.tsx` | 只保留“全部签到”“添加账号”两个全局动作 |
| `src/capabilities/account-center/usage.tsx` | 本轮保留为辅助信息展示，不再作为一级 tab |
| `src/capabilities/account-center/columns.ts` | 删除 15 列功能矩阵所需列定义，改为平台卡动作定义 |
| `src/capabilities/account-center/action-state.ts` | 删除恢复、凭据刷新按钮相关状态；保留签到/切换/领取/用量状态 |
| `src/capabilities/account-center/platform-presentation.ts` | 按最终功能矩阵调整平台展示文案 |
| `src/capabilities/account-center/card-presentation.ts` | 按最终功能矩阵调整卡片展示字段 |

### 5.3 测试文件

| 文件 | 改动 |
| --- | --- |
| `src/capabilities/account-center/action-state.test.ts` | 删除已移除动作断言；补新动作集合断言 |
| `src/capabilities/account-center/columns.test.ts` | 删除功能矩阵列断言；补平台卡动作断言 |
| `src/capabilities/account-center/platform-presentation.test.ts` | 按新矩阵更新 |
| `src/capabilities/account-center/card-presentation.test.ts` | 按新矩阵更新 |
| `src/capabilities/account-center/use-row-drag.test.ts`、`use-group-drag.test.ts` | 若平台卡仍支持排序则保留；否则删除相关测试并同步组件 |

### 5.4 账号配置页同步改造

| 文件 | 改动 |
| --- | --- |
| `src/capabilities/schedules/` | 删除；定时任务不再占一级导航位 |
| `src/capabilities/account-config/manifest.ts` | 删除；账号配置不再占一级导航位 |
| `src/capabilities/account-config/page.tsx` | 只保留运行参数，作为设置页「账号配置」标签内容 |
| `src/capabilities/settings/page.tsx` | 设置页新增「定时任务」与「账号配置」两个标签，分别承载调度卡与运行参数 |
| `src/capabilities/account-config/platform-config-card.tsx` | 删除；账号中心已经按平台展示核心动作，不再保留重复的平台 × 功能矩阵 |
| `src/capabilities/account-config/board.ts`、`board.test.ts` | 随平台配置卡一起删除 |
| `src/capabilities/account-config/platform-features.tsx` | 删除未使用的旧平台功能开关组件 |
| `src/capabilities/account-config/schedule-card.tsx` | 由新的“定时任务”一级页复用；“猫猫旅行参与账号”改为“猫猫旅行领取参与账号” |

---

## 6. 后端改造清单

### 6.1 能力矩阵与功能开关

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/app/capability.rs` | 本轮保留能力表作为后端内部判据，前端不再渲染 15 列矩阵；平台格子的物理收敛留到后续，避免本轮同时改采集/下载等范围外逻辑 |
| `src-tauri/src/app/features.rs` | 删除 `RESTORE` 显示开关；`CHECKIN`、`SWITCH`、`SWITCH_IDE`、`SWITCH_IDEA`、`TRAVEL` 保留；“领取”沿用 `claim` |
| `src-tauri/src/app/config.rs` | `AccountsConfig` 增加 `session_restore_retries` 与 `session_restore_backoff_secs`，带默认值；新增猫猫旅行领取与凭据周期校验的定时任务默认规则 |

### 6.2 账号域

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/app/accounts/switch.rs` | 保留已有 WorkBuddy 会话恢复调用；失败后改为后台退避重试；不再提示用户点恢复按钮 |
| `src-tauri/src/app/accounts/credential_refresh.rs` | 保留内部刷新逻辑；供启动、查询、切换、定时任务调用 |
| `src-tauri/src/app/accounts/cloud.rs` | 保留云端校验内部机制；不新增前端命令 |
| `src-tauri/src/app/accounts/taskboard.rs`、`task_resolver.rs`、`taskflags.rs` | 按新任务类型收敛；删除会话管理/独立恢复/账号配置 tab 对应任务 |
| `src-tauri/src/app/accounts/view.rs` | 删除 `restore`、`sessions`、`hub` 相关视图字段或改为内部使用 |
| `src-tauri/src/app/accounts/mod.rs` | 模块出口同步 |

### 6.3 定时任务

| 文件 | 改动 |
| --- | --- |
| `src-tauri/src/app/task_registry.rs` | 复用现有 `TravelRound` / `StatusRound` / `TokenRefresh`；不新增任务类型；猫猫旅行任务名改为“猫猫旅行领取”，明确包含奖励领取 |
| `src-tauri/src/app/schedule/mod.rs` | 调度循环读同一份任务规则；不另建轮询 |
| `src-tauri/src/app/config.rs [schedule]` | 保留现有任务默认规则与用户已改时间的能力 |

### 6.4 技能 / MCP 独立入口

| 文件 | 改动 |
| --- | --- |
| `src/capabilities/hub/manifest.ts` | 作为独立一级能力注册 |
| `src-tauri/src/app/hub/*` | 本轮不改业务逻辑 |
| `src-tauri/src/desktop/commands/*` | `hub_*` 命令分发保持不变 |

---

## 7. 命令契约变化

### 7.1 从前端契约移除

| 命令 | 原因 |
| --- | --- |
| `account_restore_sessions` | 恢复会话并入切换账号，不再独立调用 |
| `account_refresh_credential` | 凭据刷新后台化，不再作为按钮 |
| `account_refresh_credentials` | 批量刷新后台化，不再作为按钮 |
| `account_scan_platform` | 扫描作为添加账号内部步骤，不再由账号卡直接调用 |

> 后端内部函数可以保留，供切换、查询、定时任务调用；这里只指 `src/lib/cmd.ts` 的前端可见契约与动作表。

### 7.2 保留

| 命令族 | 用途 |
| --- | --- |
| `account_switch`、`account_switch_codebuddy` | 切换账号与 CodeBuddy 落位 |
| `checkin_run`、`checkin_batch`、`checkin_refresh` | 签到与积分查询 |
| `model_free_quota*` | WorkBuddy 模型免费额度显示 |
| `activity_claim`、`zcode_claim_*` | 领取动作 |
| `account_usage` | 用量辅助展示 |
| `account_scan` | 添加账号内部步骤 |
| `hub_*` | 技能/MCP 独立入口 |

### 7.3 同步要求

- `src/lib/cmd.ts` 的参数表、返回表、文案表、命令名单四处同步。
- `src-tauri/src/desktop/web.rs` 分发表同步。
- 改 IPC 类型后跑标准后端测试命令，让前端类型文件重新生成；跑完检查 `git status` 并将类型变更纳入改动。
- 命令分发表与前端命令名单成对修改，契约测试必须过。

---

## 8. 借鉴功能如何落地

| 参考项目 | 借鉴点 | 落地位置 |
| --- | --- | --- |
| `all-api-hub` | 多平台一屏看板、统一签到、查询顺带健康判断 | 平台分组卡片 + 顶部“全部签到”；凭据失效由云端校验内嵌判断 |
| `zcode-switch` | 切换前保存现场、切换后恢复 | `account_switch` 已含会话恢复；失败后台退避重试 |
| `golang-oauth2` | provider 适配器接口形态 | 平台差异继续收在 provider 模块，不在页面写平台特判 |
| `new-api` | 用量口径与前置校验思路 | 模型用量显示保留；云端校验内嵌；不引入网关业务 |
| `ory-fosite` | 令牌生命周期语义 | 后台刷新与失效重授权；不引入 OAuth 服务端 |

明确不引入：反代、API 密钥库、跨站比价、WebDAV 同步、OAuth/OIDC 服务端、Passkey、2FA、插件市场。

---

## 9. 实施顺序

1. **写文档**：本文件先落盘，作为本轮唯一真源。
2. **前端信息架构**：先改账号中心页面结构、平台卡、顶部动作；删除功能矩阵。
3. **命令契约**：同步删除前端不再调用的命令，跑契约测试。
4. **后端能力矩阵**：按最终 6 类重写 `capability.rs` 与 `features.rs`。
5. **恢复与凭据后台化**：合并恢复会话、后台退避重试、凭据刷新内化。
6. **定时任务外置**：猫猫旅行领取、凭据周期校验进统一调度器。
7. **技能/MCP 独立入口**：从账号中心移除 tab，注册独立一级入口。
8. **测试与浏览器验收**：按第 10 节执行。

每一步只做当前步骤涉及文件，不顺手修范围外问题；发现范围外问题记录位置与现象，不自行修复。

---

## 10. 测试与验收

### 10.1 必跑命令

```powershell
npm test
npm run build
npm run test:rust
```

- 重负载命令走仓库提供的包装脚本；并发只许降不许升。
- 后端测试会重新生成前端类型；跑完检查 `git status`，把类型变更一起纳入改动。
- 不删测试、不降断言、不忽略错误。

### 10.2 浏览器验收清单

使用内置浏览器打开项目，逐项确认：

1. 账号中心顶部只有“全部签到”“添加账号”。
2. 账号中心按平台分组，每组一张卡。
3. WorkBuddy 国内卡有：签到、切换账号、切换 IDE、切换插件、领取、积分/用量。
4. WorkBuddy 国际卡有：切换账号、积分/用量；没有签到按钮。
5. ZCode 卡有：切换账号、领取、额度。
6. Qoder / ima / Trae 卡有：签到、积分；没有切换/会话/技能按钮。
7. 豆包卡只有积分。
8. 账号中心不再出现 15 列功能矩阵。
9. 账号卡上不再有：恢复会话、刷新凭据、会话管理、技能与 MCP。
10. 技能与 MCP 作为独立一级入口可打开，内容与改造前一致。
11. 定时任务页可以看到并控制：统一签到、积分/额度刷新、猫猫旅行领取、凭据周期校验。
12. 切换 WorkBuddy 账号后会话自动恢复；失败场景后台重试，不弹“点恢复对话”提示。
13. 凭据失效时只出现“重新授权”提示。
14. 模型免费额度在 WorkBuddy 国内/国际卡上仍显示。
15. 控制台无报错，SSE 事件正常，日志无敏感信息。

### 10.3 不通过处理

- 测试失败先判断是否本轮改动引起。
- 不通过则修复本轮代码，不改测试断言、不跳过错误。
- 范围外问题只报告，不在本轮修。

---

## 11. 风险与回滚

| 风险 | 处置 |
| --- | --- |
| 误删旧账号数据 | 本轮不执行任何数据删除/清空；旧库原样保留 |
| 技能/MCP 入口丢失 | 拆入口与删除 tab 在同一次改动完成，浏览器验收第 10 项必须通过 |
| 恢复会话失败被静默吞掉 | 后台重试 5 次后只记日志；日志必须含失败原因与次数 |
| 凭据后台刷新误判失效 | 只有云端明确 401/403 才判失效；网络失败回退本机判断 |
| 定时任务重复执行 | 复用统一调度器幂等标记，不新增第二套轮询 |
| 平台差异写回页面 | 平台差异只改 provider / capability 表；页面不写 `if platform === ...` |
| 改错其他能力 | 严格按第 1.2 节边界；每步 diff 检查只含本轮文件 |

---

## 12. 本轮完成定义

同时满足以下条件才算完成：

- 文档与实现一致；
- 账号中心达到第 2、3 节状态；
- 技能/MCP 独立入口可用；
- 定时任务外置完成；
- 命令契约与类型文件同步；
- 三个测试命令全部通过；
- 浏览器验收 15 项全部通过；
- 报告里未实际执行的测试不得写为通过。
