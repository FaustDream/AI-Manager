# Reflow 订单归集能力迁移规划

## 目标与边界

把 `D:\reflow` 的订单归集能力完整迁入 AI Manager：四平台（闲鱼 / 京东 / 淘宝 / 拼多多）扫码登录、后台抓取、统一订单模型、数据总览与趋势分析、筛选导出。

已确认的决策：

- 四个平台一起做，不留缺口。
- 不做 MITM 兜底通道（不装根证书、不改系统代理）。
- 不迁移 Reflow 旧订单缓存，新项目从空数据开始。
- 不提供被动捕获（用户浏览订单页时自动抓包）：主动抓取本身覆盖全部场景，省掉 Electron 注入桥那一整条链。

不变量（来自 `AGENTS.md`，全篇遵守）：

- 订单数据是新增独立数据，不碰 `data/app.db`、`data/accounts.dat`、`data/backups/`，不做删除/清空/上传。
- Cookie、令牌不进代码、日志、Git、界面；订单库里只存订单字段，不存凭据。
- 命令经 `src/lib/cmd.ts` 单一入口，错误话术与忙碌态不进页面。
- 确认弹窗走 `src/components/ui/confirm.tsx`，不用原生 `confirm`。
- 事件走后端 `app/events.rs` → 前端 `src/lib/events.ts` 的 SSE 单一通道。
- 表格基于 `src/components/ui/table.tsx` 的列定义，不手写裸表格。
- 阈值进 `AppConfig.orders`，不散落硬编码。

---

## 架构总览：Electron 能力在 Tauri 上的替代

这是整份规划的核心。Reflow 的抓取链路依赖 Electron 的三个能力，AI Manager 里都有对应物：

| Electron 里的东西 | Reflow 用法 | AI Manager 的替代 |
|---|---|---|
| `BrowserWindow({ show:false, partition })` | 隐藏签名宿主，跑京东 `PSign`、闲鱼页面 mtop SDK、拼多多 anti_content hook | **CDP 控制的独立 Chrome/Edge 实例**：每个平台一个持久 `--user-data-dir`，`--remote-debugging-port=0`，无头运行；登录时开有头窗口 |
| `session.cookies.get({})` | 读平台分区 Cookie 串 | CDP `Network.getCookies`（必要时 `Storage.getCookies` 读 CHIPS 分区值） |
| `webContents.executeJavaScript()` | 在页面主世界算签名、发请求、读 DOM 二维码 | CDP `Runtime.evaluate`（`awaitPromise: true`）；注入用 `Page.addScriptToEvaluateOnNewDocument` |
| `electron.net.request` | 主进程 HTTP，跟随系统代理 | `app/net.rs` 的 `Http` trait + `RealHttp`；系统代理从注册表读取后显式配 `reqwest::Proxy` |
| `QrLoginService` + 三种策略 | 二维码登录 | 同样三种策略，二维码图片经事件推给前端弹窗；复用 CDP 会话完成"扫码后跳转落地" |

**现成基础设施可以直接复用**：`src-tauri/src/app/accounts/browser_login.rs` 已经实现了"探测 Chrome/Edge → 临时 profile → `DevToolsActivePort` 读端口 → CDP over WebSocket → `Network.getCookies` → 轮询 → 事件推送"整条链。把它里面的 CDP 客户端骨架抽成 `src-tauri/src/app/cdp.rs` 共享模块，浏览器登录和订单抓取各用自己的会话实例（登录用临时 profile，订单用平台持久 profile，两者不混）。

数据流：

```
React 页面 capabilities/orders
  │  runCmd/queryCmd → POST /cmd
  ▼
desktop/commands/orders.rs（只做转接）
  ├── app/orders/session.rs ── CDP WebSocket ──> Chrome/Edge 实例
  │                                                ├─ data/orders/profiles/<platform>/（持久 Cookie）
  │                                                ├─ Runtime.evaluate（签名 / 页面 SDK / 二维码 DOM）
  │                                                ├─ Network.getCookies（登录态）
  │                                                └─ Page.navigate（登录跳转落地）
  ├── app/orders/fetch/*.rs ── reqwest / 宿主页面 fetch ──> 平台订单接口
  ├── app/orders/adapters/*.rs ──> 统一订单
  ├── app/orders/store.rs ──> data/orders.db
  └── app/events.rs ── SSE /events ──> React 页面（进度 / 登录 / 新单到达）
```

平台会话目录 `data/orders/profiles/<platform>/` 是凭据载体，属于新增的敏感数据：不进 Git、不进诊断包、不进日志、清空订单时不动它（重新登录才换）。

---

## 后端落点（Rust）

新增 `src-tauri/src/app/orders/`：

| 文件 | 职责 | 从 Reflow 的哪里来 |
|---|---|---|
| `mod.rs` | 模块出口、平台常量、会话/存储句柄 | — |
| `types.rs` | `Order`、`AccountInfo`、`PageInfo`、`OrderState`、`FetchEvent`、`LoginStatus`、`ExportColumn`。全部 `cfg_attr(feature = "ts", derive(ts_rs::TS))` 导出到 `src/lib/types/` | `src/shared/types/order.ts`、`src/shared/types.ts` |
| `state.rs` | `order_state_of(status, paid_amount) -> OrderState`，五态归一状态机 | `src/shared/order-state.ts` |
| `store.rs` | `data/orders.db` 建表、按平台/时间/状态筛选、去重写入、导出取数 | `src/main/order-cache.ts` |
| `config.rs` | `AppConfig.orders` 的配置结构（见下） | — |
| `session.rs` | Chrome/Edge 探测、持久 profile 启动、CDP 连接与四个原语（evaluate / cookies / navigate / add_init_script）、会话复用与清理 | `browser_login.rs` 抽出的 CDP 骨架 + `host-window.ts` |
| `login.rs` | 四平台二维码登录策略与状态机 | `src/main/qr-login.ts` |
| `adapters/mod.rs` | 平台适配器 trait：URL 路由规则 + `parse(raw_json) -> Vec<Order>` + 分页信息 | `platform/adapter.ts`、`registry.ts`、`capture-engine.ts` 的路由与去重部分 |
| `adapters/jd.rs` | `pcorder_center_list` 响应解析（两种 data 包裹）、空壳响应判定 | `platform/jd.ts`、`jd-api-fetch.ts` |
| `adapters/taobao.rs` | mtop 协议树解析（`hierarchy.structure.orderContainer` + `global.pageControl`） | `platform/taobao.ts`、`taobao-api-fetch.ts` |
| `adapters/pdd.rs` | v4 `orders` 解析、offset 游标读取 | `platform/pdd.ts`、`pdd-api-fetch.ts` |
| `adapters/xianyu.rs` | 闲鱼 `items` 解析、图片 URL 压缩、ret 文案分类 | `platform/xianyu.ts`、`xianyu-fetch.ts` |
| `fetch/mod.rs` | 抓取编排入口、取消标志、分页终止条件、增量判定（本地已知单号整页命中即停） | `platform/fetch-runner.ts` |
| `fetch/jd.rs` | 隐藏宿主等 `PSign`/`SHA256` → 逐年逐页在页面里 `fetch` → 解析 | `platform/jd-api-fetch.ts` |
| `fetch/taobao.rs` | mtop H5 本地 md5 签名 → token 引导/重签 → 协议树翻页；宿主页预热续期 | `platform/mtop-h5.ts`、`taobao-api-fetch.ts` |
| `fetch/pdd.rs` | Cookie 直连 + offset 游标翻页；不完整时截获 `anti_content` 走第二通道 | `platform/pdd-api-fetch.ts` |
| `fetch/xianyu.rs` | 宿主页面调 `window.lib.mtop.request`（appKey `34839810`），`lastEndRow` 翻页 | `platform/xianyu-fetch.ts`、`xianyu-host.ts` |
| `export.rs` | CSV / XLSX（多 Sheet、列选择）；商品只导出名称，不导出图片与链接 | `src/main/export/*` |
| `events.rs` | 事件名常量与载荷结构：`orders:fetch`、`orders:login`、`orders:captured` | `shared/types.ts` 的事件接口 |

新增 `src-tauri/src/desktop/commands/orders.rs`，在 `commands/mod.rs` 注册，在 `desktop/web.rs` 的分发表里成对加分支。`Cargo.toml` 新增依赖：`md-5`（mtop H5 签名）、`rust_xlsxwriter`（Excel 导出）。

`AppConfig.orders` 的字段（全部进 `config.rs` 的默认值与 `config.json`）：

- `years`：京东 `range='all'` 追溯年数
- `page_delay_ms`：翻页间隔
- `request_timeout_secs`、`page_timeout_secs`：请求与页面脚本超时
- `max_pages`：各平台安全上限
- `session_ready_timeout_secs`：等页面 SDK 就绪的时限
- `qr_ttl_secs`、`poll_interval_ms`：登录二维码有效期与轮询间隔
- `page_size`：拼多多每页条数

---

## 四平台实现路径

### 登录

| 平台 | 方式 | 具体做法 |
|---|---|---|
| 淘宝 | 原生二维码 | 宿主页面执行 `fetch` 调 `qrlogin.taobao.com/qrcodelogin/generateQRCode4Login.do`，把图片 URL 回传前端；轮询 `qrcodeLoginCheck.do`，返回码 `10000/10001/10006/10004` 映射为等待/已扫/成功/过期。确认后**清掉旧 `unb`**，再用 CDP `Page.navigate` 走完一次性跳转页和落地页，以 `Network.getCookies` 里出现 `unb@taobao` 为准；1.5 秒后复查，防"先写后撤"的假成功。 |
| 闲鱼 | 有头小窗 | 同进程起可见窗口打开 `passport.goofish.com/mini_login.htm`，用户点扫码登录用闲鱼 App 扫；轮询 Cookie 判断 `unb` 落在 `taobao` 或 `goofish` 域（任一即可）。成功后关窗口，抓取复用同一持久 profile。 |
| 京东 | DOM 提取二维码 | CDP 打开 `passport.jd.com/new/login.aspx`，`Runtime.evaluate` 读页面里的 `img`/`canvas`，转 dataURL 推给前端；二维码自动刷新时把新图随状态一起回传（否则用户扫作废的码，手机显示成功而 PC 永远等待）。Cookie 判定 `thor` 或 `pin` 任一。 |
| 拼多多 | DOM 提取二维码 | CDP 打开 `mobile.yangkeduo.com/login.html`，先点"扫码登录"页签，再提取 base64 二维码；判定 `PDDAccessToken@yangkeduo`。 |

四个平台共用一套登录会话状态机（`starting → waiting → scanned → success / expired / failed / cancelled`），进度经 `orders:login` SSE 事件推送；二维码图片只走事件，不写盘。

### 抓取

| 平台 | 签名来源 | 抓取路径 |
|---|---|---|
| 京东 | 页面 `window.PSign.sign()` + `window.SHA256`（算法在页面 JS 里，不逆向） | CDP 宿主打开 `order.jd.com/center/list.action` → 轮询等签名器就绪（最多 `session_ready_timeout_secs`）→ 逐年（`d=2` 今年 / `d=YYYY` 往年）逐页在页面里执行 `jdApiCallScript` 同款 IIFE（`fetch` + `credentials:'include'`）→ Rust 解析。用 `classifyJdPage` 区分"该年到底"（空壳响应 + 已取到过数据）、"登录失效"、"真异常"；正 20 整数倍时要多翻一页。 |
| 淘宝 | 本地 md5：`md5(token & t & appKey & dataJson)`，token 取 `_m_h5_tk` 第一段 | CDP `Network.getCookies` 读 Cookie，按 `_m_h5_tk, _m_h5_tk_enc, cookie2, unb, _tb_token_` 顺序前置（长 Cookie 头截断时先丢末尾）→ Rust reqwest 发 mtop h5 → 响应 `set-cookie` 里的新 token 用 CDP `Network.setCookie` 写回 profile 供翻页复用 → `taobaoPageInfo` 读 `hasMore`/`nextPageIndex`。风控 ret（`FAIL_SYS_USER_VALIDATE`、`RGV587_FLAG`）必须先于会话过期判定。抓取前开一次宿主页预热，让 SSO 续短命 Cookie。 |
| 拼多多 | 主通道无签名（纯 Cookie），兜底通道用页面自己算的 `anti_content` | `PDDAccessToken` 作 `AccessToken`/`token` 头，POST `order_list_v4`，body `{type:'all',page:1,size:30,origin_host_name:'mobile.yangkeduo.com'}`；**翻页游标 = 上一批最后一条的 `offset`（fallback `order_sn`），不是页号 × 30**。空页/末页不满/重复批分别判定抓到底。不完整时用 `Page.addScriptToEvaluateOnNewDocument` 注入 hook 记录页面自己发出的 `anti_content`，再按 `scene:'order_list_h5'` 参数重抓。 |
| 闲鱼 | 页面官方 `window.lib.mtop.request`（CHIPS 分区 Cookie 只能在浏览器态用） | CDP 宿主打开 `www.goofish.com/bought` → 等 `lib.mtop` 就绪 → 每页 `Runtime.evaluate` 调 `buildXianyuMtopOptions` 同款参数（appKey `34839810`、`orderStatus:'ALL'`、首页不传 `offsetRow`）→ `lastEndRow` 推进，`nextPage` 兼容布尔与字符串 `"true"`。ret 里的 `FAIL_SYS_USER_VALIDATE` / `SESSION_EXPIRED` 分类成"去页面完成验证"与"重新登录"，不混为一谈。 |

每页响应都走同一条 `adapters::parse` → 去重 → 写库链路；增量抓取以本地全部单号为基准，整页全是已知单即提前收工。进度、页数、订单数、结构化位置（"第 2/9 年 · 2024 年 第 3 页"）经 `orders:fetch` 推送；新订单经 `orders:captured` 推前端刷新，不另建通道。

网络层注意：Reflow 用 Electron `net` 是因为它跟随系统代理；`reqwest` 默认不读 Windows 系统代理设置，需要从 `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` 读 `ProxyEnable`/`ProxyServer` 显式配 `Proxy`。按 `AGENTS.md` §9，遇到网络问题先自检代理与 401/200，不要改网络代码去猜。

---

## 数据模型与存储

`data/orders.db`（新建，独立于 `app.db`）：

```sql
orders(
  platform TEXT, account TEXT, order_id TEXT,
  created_at TEXT, title TEXT, image_url TEXT,
  unit_price TEXT, paid_amount TEXT, quantity INTEGER,
  status TEXT, order_state TEXT,
  shop_name TEXT, receiver_name TEXT, receiver_address TEXT, receiver_phone TEXT,
  logistics_company TEXT, tracking_no TEXT,
  paid_at TEXT, shipped_at TEXT, completed_at TEXT,
  extra_json TEXT, updated_at INTEGER,
  PRIMARY KEY(platform, account, order_id)
)
CREATE INDEX idx_orders_created ON orders(created_at);
CREATE INDEX idx_orders_state ON orders(platform, order_state);
```

- 金额保持字符串，保留平台原始精度，不在存储层做浮点运算。
- `order_state` 在写入时由 `state.rs` 算好落库；前端统计与 Excel 导出都读这一列，保证三处口径单一来源。
- 状态归一：退款成功/已退款 → `refunded`，交易关闭/取消 → `closed`，交易成功/已完成 → `success`，退款中 → `refunding`，其余有实付按 `success`、无实付按 `pending`；未识别文案不丢单。
- 写入去重与 Reflow 一致：`platform|account|orderId`。
- 商品只导出名称，不导出图片与链接（`imageUrl` / `itemUrl` / `shopUrl` / `detailUrl` 均不进导出列）。

---

## 前端落点（React）

新增 `src/capabilities/orders/`：

| 文件 | 职责 | 从 Reflow 的哪里来 |
|---|---|---|
| `manifest.ts` | `id:'orders'`、`group:'资产'`、`fluid:true`、一句话 note | 现有 manifest 范式 |
| `page.tsx` | 两栏布局：左侧平台 + 总览/趋势/对比入口，右侧内容区；顶部统计与导出 | `components/layout/SimpleLayout.vue` |
| `platform-sidebar.tsx` | 平台列表、登录态、订单数、重新加载 | 同上 |
| `filters.tsx` | 关键词（防抖 250ms）、时间、年份、归一状态、平台原文状态 | `SimpleLayout.vue` 的筛选条 |
| `columns.ts` + `orders-table.tsx` | 共享列定义 + `components/ui/table.tsx` 表体；勾选工具条贴近表格 | `components/platform/OrderTable.vue` |
| `login-dialog.tsx` | 二维码展示、刷新、过期、取消；监听 `orders:login` | `components/platform/LoginDialog.vue` |
| `export-dialog.tsx` | 范围（筛选/勾选）、格式、列选择、分 Sheet | `components/export/ExportDialog.vue` |
| `overview/` | `OverviewPane`、`TrendsPane`、`ComparePane` + 手写 SVG 图表 `BarChart`/`DonutChart`/`GaugeChart`/`LineChart`/`HeatCalendar`/`StateFlow` | `components/overview/*.vue`，**不引图表库** |
| `stats.ts` + `stats.test.ts` | 金额口径、业务线、时间解析（纯函数） | `utils/order-stats.ts` + 其测试 |
| `overview-model.ts` + `overview-model.test.ts` | 五态分布、月度序列、平台×状态矩阵、筛选分层 | `utils/overview-model.ts` + 其测试 |

配套修改：

- `src/app/shell/nav-icons.ts`：`orders` → `lucide-react` 的 `ShoppingBag`（不混图标集）。
- `src/lib/cmd.ts`：`CmdArgs` / `CmdReturn` / `CMD_LABELS` / `KEY_ACTIONS` 四处同步加命令；TS 类型从 `src/lib/types/` 导入，不手写。
- `src/lib/types/`：由 `npm run test:rust`（带 ts feature）生成，跑完检查 `git status` 一并提交。
- `src/capabilities/settings/`：加订单页入口与"订单数据"说明（路径、隐私口径、清空需二次确认）。
- `CHANGELOG.md`：改动进「未发布」段，版本号保持 2.1.0 不动。

命令清单（`cmd.ts` 与 `web.rs` 成对）：

```
orders_platforms          平台列表 / 登录态 / 订单数
orders_list               分页查询 + 筛选 + 排序
orders_facets             年份 / 状态 / 平台筛选项
orders_stats              状态分布 / 月度序列 / 平台矩阵
orders_fetch_start        启动抓取（platform, range, years, incremental）
orders_fetch_cancel       取消抓取
orders_login_start        开始登录（返回二维码或打开小窗）
orders_login_status       当前登录状态
orders_login_cancel       取消登录
orders_logout             退出某平台
orders_export             导出 xlsx / csv（orders, columns, layout, includeImages）
orders_clear              清空订单（前端必须走统一确认封装）
```

SSE 事件：`orders:fetch`、`orders:login`、`orders:captured`，全部经 `app/events.rs` 发出、`src/lib/events.ts` 监听。

---

## 测试

后端（`npm run test:rust`，已含类型生成）：

- 四个 `adapters/*.rs`：用 Reflow 的 `testdata/`、`dev-fixtures/` 与 `platform/__tests__/` 里的响应样本做解析 fixture 测试，断言订单字段与分页信息。
- `state.rs`：把 `order-state.ts` 的边界文案（"退款成功后关闭"、"退款关闭"、"超时未付款"）逐条搬成测试。
- 分页终止条件：京东 `classifyJdPage` 的空壳/登录/异常三分支、淘宝 `pageControl` 与游标不推进、拼多多 offset 游标与重复批、闲鱼 `nextPage` 布尔/字符串兼容。
- `store.rs`：用 `tempfile` 建独立库，测去重、筛选、原子写；**测试绝不碰 `data/`**。
- 命令契约：`web.rs` 分发表与前端名单成对校验。

前端（`npm test` / `npm run build`）：

- `stats.test.ts`、`overview-model.test.ts` 从 Reflow 的 `__tests__` 移植，保留"点状态卡数字不跳""占比分母是全部订单金额"这些口径断言。
- `npm run build` 跑 `tsc --noEmit + vite build`，确认命令类型与生成类型一致。

提交前按 `AGENTS.md` §4 跑齐三项，未实际执行的测试不得报告通过。

---

## 风险与约束

- **平台接口与签名随时变**：京东 h5st 依赖订单页 JS、闲鱼依赖页面 SDK、淘宝 mtop 参数来自抓包、拼多多 offset 语义来自逆向。每个平台适配器保持独立，失败时日志留 `ret`/`code` 原文（`cmd.ts` 已有脱敏规则），阈值全进 `AppConfig.orders`，便于单独跟进。
- **凭据隔离**：CDP profile 是唯一持久化登录态的地方；订单库、导出文件、日志、诊断包都不含 Cookie/令牌。抓取时 Cookie 串只在内存里拼接，日志只记字节数与关键 Cookie 是否存在。
- **风控与验证码**：遇到滑块/人机验证，链路到此为止，提示用户去平台页面完成，不做无意义重试；同一平台每次抓取只弹一次登录引导。
- **个人信息**：订单含收货人、电话、地址，"清空订单"必须走统一确认弹窗并明确不可撤销；订单库不上传、不进诊断包。
- **未提交改动**：当前工作区有 27 个未提交文件（账号配置 / 调度 / 技能 / 设置重构）。开工前先把这批改动提交或由用户自行处理，避免与新功能混在一次提交里回滚困难。
- **发布口径**：开发期版本号保持 2.1.0，改动先进 CHANGELOG「未发布」段；发布流程按 `AGENTS.md` §5 走仓库脚本。
