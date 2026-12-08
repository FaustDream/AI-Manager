# 日志可观测性改造

本文回答：从 `reference-projects/FEATURE_BORROWING.md` 的日志条目里，哪些能力值得借，本次落地了哪些。

## 可借鉴能力清单

| 来源 | 能力 | 是否落地 | 落地方式 |
| --- | --- | --- | --- |
| `vector` | 统一事件 schema + 转换链 | 部分 | 日志行已有 `schema` 与结构化字段；本次把协议升到 v2，写盘前统一补齐 `trace_id` / `labels`，调用点不用各自填写。没有引入完整 source/transform/sink 管线。 |
| `vector` | 配置校验可执行 | 否 | 本次日志筛选是运行时参数，不涉及启动配置；超出当前范围。 |
| `loki` | 按标签索引日志流（`module/action/platform/account_id/outcome`） | 是 | `Line.labels` 随日志写入；`LogFilter.label` 支持 `key=value` 精确匹配；日志页展示高频标签并可点选筛选。旧日志按同一口径临时推导，不伪造写盘数据。 |
| `loki` | 一次操作多行走同一 trace | 是（有限） | 批次行复用 `batch` 作 `trace_id`；无批次行分配独立 `trace_id`。日志页可按链路收窄，明细与详情显示链路号。**未做跨异步任务的自动 trace 传播**，所以不声称所有步骤天然同链。 |
| `grafana` | 保存查询为视图 / 变量切换 | 是 | `SavedLogView` 保存视图、时间窗、级别、模块、关键词、结果、触发方、主体、标签、链路、行数与成功行折叠状态；本机 `localStorage` 持久化，同名覆盖。 |
| `grafana` | 异常趋势面板 | 是（轻量） | 当前结果的异常按时间等分 12 桶，次数按合并前真实发生数计算；只判断「还在不在发生」，不引图表库。 |
| `grafana` | 告警规则 | 否 | 现有「新异常提示条」保留；真正的规则引擎与通知渠道超出本次范围。 |

## 数据契约变化

- `LOG_SCHEMA_VERSION` 由 1 升到 2。旧行缺字段按默认值读取，历史日志仍可查询。
- `Line` 新增：
  - `trace_id: string | null`
  - `labels: Record<string, string>`
- `LogFilter` 新增：
  - `trace_id: string | null`，精确匹配链路号
  - `label: string | null`，格式 `key=value`
- 标签键固定为低基数字段：`module` / `action` / `trigger` / `outcome` / `account` / `batch`。
- 没有批次号的单行也会写 `trace_id`，便于引用该行；跨行串联依赖批次号，不把独立 id 冒充成一次完整操作。

## 页面交互

- 工具栏新增「保存视图」「我的视图」，可保存、应用、删除筛选视图。
- 可观测行展示链路下拉、高频标签按钮、清除筛选与异常趋势柱。
- 日志行、异常详情显示链路与标签；点击标签或选择链路会同时作用于后端查询与实时行过滤。

## 明确不做的部分

- 不引入 Loki / Grafana 服务，也不改日志落盘位置。
- 不把自由文本（正文、证据）做成标签，避免高基数标签把查询拖垮。
- 不跨异步任务自动传播 trace；需要时能借 `batch` 串联批量动作。
- 不做告警规则引擎；保留现有新异常水位提示。
