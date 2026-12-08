// 命令调用面（架构评审 C1）：命令名单与形状在这一张表里钉死，
// 错误 kind→话术、忙碌态都收在这里——页面只表达意图，不碰传输/toast 的细节。
// 名单与 src-tauri 侧 web.rs 的分发表一一对应：改命令先改这张表（tsc 会红）。
import { useCallback, useRef, useState } from 'react';
import { toast } from '@/components/ui/toast';
// 命令面不直接 fetch：传输（HTTP /cmd + 安全头）统一在 ipc.call，
// 这里漏用一次，那条命令就会被后端安全面 403
import { call, errKind, errText } from './ipc';
import type {
  AppConfig,
  CapabilityMatrix,
  CatalogFacets,
  CatalogQuery,
  CatalogPage,
  CatalogReleasePage,
  CatalogDetail,
  CatalogOverview,
  CatalogJob,
  CatalogSyncRequest,
  CatalogRefreshReport,
  CatalogSourceStatus,
  FeatureMatrix,
  FeatureGates,
  SelfcheckReport,
  AccountDetail,
  AccountView,
  ActionResult,
  BrowserInfo,
  BrowserLoginStatus,
  ConfigSnapshot,
  HealthReport,
  LogStat,
  UpdateInfo,
  ActivityOverview,
  AddOutcome,
  ClaimOutcome,
  ClaimPlan,
  CodebuddyTargetStatus,
  CreditSnapshot,
  DailyActive,
  DeployReport,
  DidaState,
  DidaTask,
  DidaTaskInput,
  DidaMember,
  DidaListOptions,
  DidaProject,
  DidaProjectInput,
  DidaSnapshot,
  DidaView,
  Facets,
  Filter,
  HubSnapshot,
  ImportReport,
  LogLine,
  LogFilter,
  LogContext,
  LogSpan,
  LoginStart,
  Page,
  Preview,
  PurgeReport,
  RefreshReport,
  RotationPreview,
  RotationReport,
  RewardCredits,
  RecentClaim,
  RefreshRoundReport,
  RoundResult,
  ScanReport,
  SessionScanReport,
  SessionFileReport,
  SessionFileDeleteReport,
  ExportReport,
  Schedule,
  SessionRow,
  SpaceEntry,
  SpaceReport,
  SwitchResult,
  TravelPrefs,
  CatalogMergeRequest,
  CatalogFollowRow,
  StoredBoard,
  TaskBoard,
  EffectiveTask,
  ModelFreeQuota,
  QuotaBatchReport,
  AccountUsage,
  ZcodeState,
  ZcodeSettings,
  ZcodeAccountResult,
  ZcodeSwitchReport,
  ZcodeEligibility,
  ZcodeCaptchaConfig,
  ZcodeLoginStart,
  Order,
  PlatformInfo,
  FetchRequest,
  LoginStatus,
  ExportColumn,
  ExportRequest,
  OrdersExportReport,
  CacheSummary,
  DownloadType,
  DownloaderMedia,
  DownloaderTask,
  DownloaderSettings,
} from './types';

/** 每个命令一行：JS 入参。省略 `State`/`AppHandle` 这类注入参数。 */
export interface CmdArgs {
  ui_ready: void;
  app_version: void;
  app_quit: void;
  settings_get: { key: string };
  settings_set: { key: string; value: unknown };
  account_list: void;
  account_set_enabled: { iid: string; enabled: boolean };
  account_set_alias: { iid: string; alias: string };
  account_set_note: { iid: string; note: string };
  account_reward_credits: { iid: string };
  model_free_quota: { iid: string };
  model_free_quota_refresh: { iid: string; model: string };
  model_free_quota_refresh_all: { edition: 'cn' | 'intl' };
  account_usage: { iid: string };
  account_reorder: { iids: string[] };
  account_delete: { iid: string };
  account_scan: void;
  account_scan_platform: { platform: string };
  account_add_cookie: { platform: string; cookie: string; name: string };
  doubao_browser_list: void;
  doubao_browser_login_start: { browser_id?: string | null };
  doubao_browser_login_status: void;
  doubao_browser_login_cancel: void;
  account_login_start: { platform: string };
  account_reauth_start: { iid: string };
  account_refresh_all: void;
  account_rotation_preview: void;
  account_rotation_run: {
    iids?: string[] | null;
    settle_secs?: number | null;
    gap_secs?: number | null;
    restore?: boolean | null;
  };
  account_rotation_status: void;
  account_token_expiry: { iid: string };
  account_task_flags: { iid: string };
  account_task_flags_set: { iid: string; flags: Record<string, boolean> };
  account_feature_gates: void;
  account_feature_gate_platform: { platform: string; feature: string; enabled: boolean };
  account_feature_gate_account: { iid: string; feature: string; enabled: boolean };
  account_task_effective: void;
  account_task_board: void;
  account_task_board_set: { board: StoredBoard };
  account_task_board_reset: void;
  account_switch: { iid: string };
  account_switch_codebuddy: { iid: string; target: 'software' | 'idea' };
  account_codebuddy_targets: void;
  account_uid: { iid: string };
  account_current: void;
  account_switchable: void;
  account_add_prepare: { platform: string };
  account_add_finish: { platform: string };
  account_open_client: { platform: string };
  open_external: { url: string };
  open_private_browser: { url: string };
  app_show_window: void;
  hub_snapshot: void;
  hub_skill_import_many: { target: string; names: string[] };
  hub_skill_deploy: { name: string; targets: string[] };
  hub_skill_deploy_many: { names: string[]; targets: string[] };
  hub_skill_remove: { name: string; targets: string[] };
  hub_skill_delete: { name: string };
  hub_skill_delete_many: { names: string[] };
  hub_skill_import: { target: string; name: string };
  hub_skill_import_local: { path: string };
  hub_skill_import_url: { url: string };
  hub_skill_create: { name: string; text: string };
  hub_mcp_import: { text: string; targets: string[] };
  hub_mcp_import_url: { url: string; targets: string[] };
  hub_mcp_import_local: { path: string; targets: string[] };
  hub_mcp_remove: { name: string; targets: string[] };
  hub_mcp_delete: { name: string };
  hub_mcp_deploy: { name: string; targets: string[] };
  hub_mcp_deploy_many: { names: string[]; targets: string[] };
  hub_mcp_claim: { name: string; source: string; targets: string[] };
  session_scan: void;
  session_files_scan: void;
  session_files_delete: { paths: string[] };
  session_page: { cursor: string | null; limit: number; filter: Filter };
  session_preview: { key: string };
  session_running_clients: { keys: string[] };
  session_keys: { filter: Filter };
  session_facets: void;
  session_purge: { keys: string[] };
  session_pin: { keys: string[]; on: boolean };
  session_rename: { key: string; title: string | null };
  session_hide: { keys: string[]; on: boolean };
  session_tag_set: { key: string; tags: string[] };
  session_tags_of: { key: string };
  session_export: { keys: string[]; format: 'markdown' | 'json' };
  session_open_body: { key: string };
  session_open_client: { key: string };
  session_suggest_titles: { keys: string[] };
  activity_overview: { iid: string };
  activity_claim: { iid: string };
  activity_depart: { iid: string; location: number | null };
  activity_daily_status: { iid: string };
  activity_pref_set: { iid: string; enabled: boolean; location: number | null };
  checkin_credits: { iids: string[]; trigger?: 'auto' | 'user' };
  checkin_refresh: { iids: string[]; trigger?: 'auto' | 'user' };
  checkin_detail: { iid: string };
  checkin_run: { iid: string };
  checkin_batch: { iids: string[] };
  daily_state: void;
  daily_run_now: void;
  credit_claims_recent: { limit?: number | null };
  dida_state: void;
  dida_token_set: { token: string };
  dida_token_clear: void;
  dida_task_create: {
    title: string;
    project_id: string;
    content?: string | null;
    due_date?: string | null;
    priority?: number | null;
    is_all_day?: boolean | null;
  };
  dida_tasks: { project_id: string };
  dida_task_update: {
    task_id: string;
    project_id: string;
    title: string;
    content?: string | null;
    due_date?: string | null;
    priority?: number | null;
    is_all_day?: boolean | null;
  };
  dida_task_complete: { project_id: string; task_id: string };
  dida_task_delete: { project_id: string; task_id: string };
  dida_task_save: { input: DidaTaskInput };
  dida_task_detail: { project_id: string; task_id: string };
  dida_tasks_completed: { project_ids: string[]; from: string; to: string };
  dida_tasks_undone: void;
  dida_tasks_complete_many: { pairs: [string, string][] };
  dida_tasks_move: { pairs: [string, string][]; to_project_id: string };
  dida_task_assign: { project_id: string; task_id: string; username: string };
  dida_task_unassign: { project_id: string; task_id: string };
  dida_project_members: { project_id: string };
  dida_list_options: void;
  dida_project_save: { input: DidaProjectInput };
  dida_snapshot: { from: string; to: string };
  dida_view_get: void;
  dida_view_set: { view: DidaView };
  dida_task_reopen: { project_id: string; task_id: string };
  catalog_status: void;
  catalog_refresh: { request: CatalogSyncRequest };
  catalog_library: { query: CatalogQuery };
  catalog_releases: { query: CatalogQuery };
  catalog_detail: { key: string };
  catalog_overview: { scope?: string | null };
  catalog_jobs: void;
  catalog_merge: { request: CatalogMergeRequest };
  catalog_follow_list: { states?: string[] | null };
  catalog_follow_set: { key: string; state?: string | null };
  catalog_follow_progress_set: { key: string; watched?: number | null };
  catalog_source_set: { source: string; enabled: boolean; token?: string | null; clear_key?: boolean };
  catalog_retry: { id: string };
  catalog_facets: { query: CatalogQuery };
  catalog_purge_foreign: void;
  system_health: void;
  platform_capabilities: void;
  platform_features: void;
  diagnose_bundle: void;
  update_check: void;
  config_snapshot_list: void;
  config_snapshot_restore: { id: string };
  config_snapshot_clear: void;
  config_get: void;
  config_set: { config: AppConfig };
  network_selfcheck: void;
  zcode_claim_plans: { iid: string };
  // captchaParam / captchaRegion：界面完成安全验证后带回来的一次性验证票据与所属区域
  zcode_claim_run: {
    iid: string;
    planId: string;
    captchaParam?: string;
    captchaRegion?: string;
    auto?: boolean;
  };
  zcode_state: void;
  zcode_settings: void;
  zcode_settings_set: { input: ZcodeSettings };
  zcode_capture: { name?: string | null };
  zcode_switch: { iid: string; force?: boolean };
  zcode_kill: void;
  zcode_quota_refresh: { iids?: string[] | null };
  zcode_refresh_eligibility: { iids?: string[] | null };
  zcode_captcha_config: void;
  zcode_login_start: { provider: 'bigmodel' | 'zai' };
  zcode_login_cancel: void;
  log_query: { filter: LogFilter };
  log_span: void;
  log_stats: { filter: LogFilter };
  log_context: { anchor: number | null; ts: string | null; before: number; after: number };
  log_export: { path: string | null; filter: LogFilter };
  log_clear: void;
  log_action: { action: string; trigger: string; ok: boolean; ms: number; detail: string };
  log_ui: {
    level: string;
    action: string | null;
    message: string;
    evidence: string | null;
  };
  schedule_list: void;
  schedule_save: { input: Schedule };
  schedule_delete: { id: string };
  schedule_run: { id: string };
  log_level: { level: string };
  maintenance_space: void;
  maintenance_trash: void;
  maintenance_purge_trash: { tag: string | null };
  maintenance_open_data: void;
  orders_platforms: void;
  orders_all: void;
  orders_fetch_start: { request: FetchRequest };
  orders_fetch_cancel: { platform: string };
  orders_login_start: { platform: string };
  orders_login_status: { platform: string };
  orders_login_cancel: { platform: string };
  orders_logout: { platform: string };
  orders_export_columns: void;
  orders_export: { request: ExportRequest };
  orders_clear: void;
  orders_cache_summary: void;
  downloader_analyze: { url: string };
  downloader_start: { url: string; format_id?: string | null; download_type: DownloadType };
  downloader_cancel: { id: string };
  downloader_retry: { id: string };
  downloader_remove: { id: string };
  downloader_clear: void;
  downloader_tasks: void;
  downloader_settings_get: void;
  downloader_settings_set: {
    output_dir?: string | null;
    yt_dlp_path?: string | null;
    ffmpeg_path?: string | null;
  };
}

/** 每个命令一行：成功返回值（Result<T, _> 只留 T）。 */
export interface CmdReturn {
  ui_ready: string;
  app_version: string;
  app_quit: void;
  settings_get: unknown;
  settings_set: void;
  account_list: AccountView[];
  account_set_enabled: boolean;
  account_set_alias: string;
  account_set_note: string;
  account_reward_credits: RewardCredits;
  model_free_quota: ModelFreeQuota[];
  model_free_quota_refresh: ModelFreeQuota | null;
  model_free_quota_refresh_all: QuotaBatchReport;
  account_usage: AccountUsage;
  account_reorder: void;
  account_delete: boolean;
  account_scan: ScanReport;
  account_scan_platform: ScanReport;
  account_add_cookie: string;
  doubao_browser_list: BrowserInfo[];
  doubao_browser_login_start: BrowserLoginStatus;
  doubao_browser_login_status: BrowserLoginStatus;
  doubao_browser_login_cancel: BrowserLoginStatus;
  account_login_start: LoginStart;
  account_reauth_start: LoginStart;
  account_refresh_all: RefreshReport;
  account_rotation_preview: RotationPreview;
  account_rotation_run: RotationReport;
  // 后端未为状态单独生成类型，按契约内联
  account_rotation_status: { running: boolean; last: RotationReport | null };
  account_token_expiry: number | null;
  account_task_flags: Record<string, boolean>;
  account_task_flags_set: void;
  account_feature_gates: FeatureGates;
  account_feature_gate_platform: FeatureGates;
  account_feature_gate_account: FeatureGates;
  account_task_effective: Record<string, Record<string, EffectiveTask>>;
  account_task_board: TaskBoard;
  account_task_board_set: TaskBoard;
  account_task_board_reset: TaskBoard;
  account_switch: SwitchResult;
  account_switch_codebuddy: SwitchResult;
  account_codebuddy_targets: CodebuddyTargetStatus[];
  account_uid: string;
  account_current: string[];
  account_switchable: string[];
  account_add_prepare: AddOutcome;
  account_add_finish: ScanReport;
  account_open_client: boolean;
  open_external: void;
  open_private_browser: string;
  app_show_window: void;
  hub_snapshot: HubSnapshot;
  hub_skill_import_many: ImportReport;
  hub_skill_deploy: DeployReport;
  hub_skill_deploy_many: DeployReport;
  hub_skill_remove: DeployReport;
  hub_skill_delete: DeployReport;
  hub_skill_delete_many: DeployReport;
  hub_skill_import: { name: string };
  hub_skill_import_local: { name: string; description: string };
  hub_skill_import_url: { name: string; description: string };
  hub_skill_create: { name: string; description: string };
  hub_mcp_import: { names: string[]; report: DeployReport };
  hub_mcp_import_url: { names: string[]; report: DeployReport };
  hub_mcp_import_local: { names: string[]; report: DeployReport };
  hub_mcp_remove: DeployReport;
  hub_mcp_delete: DeployReport;
  hub_mcp_deploy: DeployReport;
  hub_mcp_deploy_many: DeployReport;
  hub_mcp_claim: DeployReport;
  session_scan: SessionScanReport;
  session_files_scan: SessionFileReport;
  session_files_delete: SessionFileDeleteReport;
  session_page: Page<SessionRow>;
  session_preview: Preview;
  session_running_clients: string[];
  session_keys: string[];
  session_facets: Facets;
  session_purge: PurgeReport;
  session_pin: number;
  session_rename: void;
  session_hide: number;
  session_tag_set: number;
  session_tags_of: string[];
  session_export: ExportReport;
  session_open_body: boolean;
  session_open_client: boolean;
  session_suggest_titles: [string, string][];
  activity_overview: ActivityOverview;
  activity_claim: ActionResult;
  activity_depart: ActionResult;
  activity_daily_status: DailyActive;
  activity_pref_set: TravelPrefs;
  checkin_credits: [string, CreditSnapshot][];
  checkin_refresh: RefreshRoundReport;
  checkin_detail: AccountDetail;
  checkin_run: ActionResult;
  checkin_batch: RoundResult;
  daily_state: RoundResult | null;
  daily_run_now: RoundResult;
  credit_claims_recent: RecentClaim[];
  dida_state: DidaState;
  dida_token_set: DidaState;
  dida_token_clear: DidaState;
  dida_task_create: DidaTask;
  dida_tasks: DidaTask[];
  dida_task_update: DidaTask;
  dida_task_complete: void;
  dida_task_delete: void;
  dida_task_save: DidaTask;
  dida_task_detail: DidaTask;
  dida_tasks_completed: DidaTask[];
  dida_tasks_undone: DidaTask[];
  dida_tasks_complete_many: number;
  dida_tasks_move: number;
  dida_task_assign: void;
  dida_task_unassign: void;
  dida_project_members: DidaMember[];
  dida_list_options: DidaListOptions;
  dida_project_save: DidaProject;
  dida_snapshot: DidaSnapshot;
  dida_view_get: DidaView;
  dida_view_set: DidaView;
  dida_task_reopen: DidaTask;
  catalog_status: CatalogSourceStatus[];
  catalog_refresh: CatalogRefreshReport;
  catalog_library: CatalogPage;
  catalog_releases: CatalogReleasePage;
  catalog_detail: CatalogDetail | null;
  catalog_overview: CatalogOverview;
  catalog_jobs: CatalogJob[];
  catalog_merge: string;
  catalog_follow_list: CatalogFollowRow[];
  catalog_follow_set: string;
  catalog_follow_progress_set: string;
  catalog_source_set: CatalogSourceStatus[];
  catalog_retry: CatalogRefreshReport;
  catalog_facets: CatalogFacets;
  catalog_purge_foreign: number;
  system_health: HealthReport;
  platform_capabilities: CapabilityMatrix;
  platform_features: FeatureMatrix;
  diagnose_bundle: string;
  update_check: UpdateInfo;
  config_snapshot_list: ConfigSnapshot[];
  config_snapshot_restore: ConfigSnapshot;
  config_snapshot_clear: void;
  config_get: AppConfig;
  config_set: void;
  network_selfcheck: SelfcheckReport;
  zcode_claim_plans: ClaimPlan[];
  zcode_claim_run: ClaimOutcome;
  zcode_state: ZcodeState;
  zcode_settings: ZcodeSettings;
  zcode_settings_set: ZcodeSettings;
  zcode_capture: ZcodeAccountResult;
  zcode_switch: ZcodeSwitchReport;
  zcode_kill: ZcodeState;
  zcode_quota_refresh: QuotaBatchReport;
  zcode_refresh_eligibility: ZcodeEligibility[];
  zcode_captcha_config: ZcodeCaptchaConfig;
  zcode_login_start: ZcodeLoginStart;
  zcode_login_cancel: void;
  log_query: LogLine[];
  log_span: LogSpan;
  log_stats: LogStat[];
  log_context: LogContext;
  log_export: string;
  log_clear: void;
  log_action: void;
  log_ui: void;
  schedule_list: Schedule[];
  schedule_save: Schedule;
  schedule_delete: void;
  schedule_run: string;
  log_level: void;
  maintenance_space: SpaceReport;
  maintenance_trash: SpaceEntry[];
  maintenance_purge_trash: number;
  maintenance_open_data: void;
  orders_platforms: PlatformInfo[];
  orders_all: Order[];
  orders_fetch_start: boolean;
  orders_fetch_cancel: boolean;
  orders_login_start: LoginStatus;
  orders_login_status: LoginStatus;
  orders_login_cancel: LoginStatus;
  orders_logout: void;
  orders_export_columns: ExportColumn[];
  orders_export: OrdersExportReport;
  orders_clear: number;
  orders_cache_summary: CacheSummary[];
  downloader_analyze: DownloaderMedia;
  downloader_start: string;
  downloader_cancel: void;
  downloader_retry: void;
  downloader_remove: void;
  downloader_clear: void;
  downloader_tasks: DownloaderTask[];
  downloader_settings_get: DownloaderSettings;
  downloader_settings_set: void;
}

export type CmdName = keyof CmdReturn;

interface CmdOpts {
  /** 自己处理错误（登录向导要把错误写进内部状态）；缺省统一 toast */
  onError?: (e: unknown) => void;
  /** 按动作覆盖 kind→下一步指引 */
  hint?: Record<string, string>;
}

type CmdRest<K extends CmdName> = CmdArgs[K] extends void
  ? [args?: undefined, opts?: CmdOpts]
  : [args: CmdArgs[K], opts?: CmdOpts];

/** kind→下一步指引：错误话术的第二行，一处维护。 */
const KIND_HINT: Record<string, string> = {
  client_running: '客户端没能自动关闭，请从托盘退出后再试',
  conflict: '存在冲突（同名或未归档等），先处理冲突再试',
  auth_expired: '登录态已失效，请在客户端重新登录后再扫描一次',
  rate_limited: '平台限流了，稍等几分钟再试；也可以在设置里调低签到并发',
  activity_closed: '平台活动暂未开放或已结束，过一段时间再试',
  provider: '平台接口没按预期返回：先点「刷新凭据」，仍失败就在客户端重新登录该账号',
  crypto: '本机凭据解密失败：Windows 加密绑定当前用户，换机器或换用户后需重新登录',
  write_failed: '写入本机文件失败：检查磁盘空间与杀毒软件的实时扫描后重试',
  session_state_missing: '该客户端还没有可读的登录态：在客户端里登录一次该账号，再扫描',
  profile_mismatch: '登录态档案与当前账号不符：在客户端里重新登录一次该账号',
  unsupported: '该平台不提供这个能力（平台限制，不是本工具漏做）',
};

/**
 * io 是最杂的一类：超时、磁盘满、权限拒绝都归它。**不能一律劝人开代理**——
 * 磁盘满了让人去开代理只会更迷惑。按原文分流成「网络」与「本机读写」两条路。
 *
 * 网络那条的措辞对齐总纲 P0-1：国际版域名直连必然超时，而浏览器能上网，
 * 用户第一反应是「软件坏了」，所以要把「系统代理」这个真实原因直接说出来。
 */
const NET_WORDS = /超时|timeout|timed out|连接|connect|dns|代理|proxy|network| unreachable/i;
function ioHint(message: string): string {
  return NET_WORDS.test(message)
    ? '若浏览器能上网而这里超时，多半是系统代理没开：设置 → 关于 → 网络自检，或按系统「Internet 选项」启用代理'
    : '本机读写失败：检查磁盘空间、目录权限与杀毒软件的实时扫描后重试';
}

/** 错误话术：message 为主体，kind 有指引时补一行下一步。 */
export function errMsg(e: unknown, hint?: Record<string, string>): string {
  const kind = errKind(e) ?? '';
  const overrides = { ...hint };
  const guide = overrides[kind] ?? KIND_HINT[kind] ?? (kind === 'io' ? ioHint(errText(e)) : undefined);
  const text = errText(e);
  return guide ? `${text}\n${guide}` : text;
}

/** 命令 → 人话动作名。执行动作是给人看的，不能只留 `session_purge` 这种键。 */
const CMD_LABELS: Record<string, string> = {
  ui_ready: '界面就绪',
  app_version: '读取版本号',
  app_quit: '退出应用',
  app_show_window: '显示主窗口',
  settings_get: '读取设置',
  settings_set: '修改设置',
  account_list: '读取账号列表',
  account_set_enabled: '启用/停用账号',
  account_set_alias: '设置账号别名',
  account_set_note: '设置账号备注',
  account_reward_credits: '读取奖励积分明细',
  model_free_quota: '读取模型免费额度',
  model_free_quota_refresh: '刷新模型免费额度',
  model_free_quota_refresh_all: '一键刷新平台模型免费额度',
  account_usage: '读取账号本地用量',
  account_reorder: '调整账号顺序',
  account_delete: '删除账号',
  account_scan: '扫描账号',
  account_scan_platform: '扫描指定平台账号',
  account_add_cookie: '用 Cookie 添加账号',
  doubao_browser_list: '探测可用浏览器',
  doubao_browser_login_start: '豆包浏览器登录',
  doubao_browser_login_cancel: '取消豆包浏览器登录',
  account_login_start: '开始添加账号',
  account_reauth_start: '重新授权账号',
  account_refresh_all: '刷新账号状态',
  account_rotation_preview: '预览凭据轮换',
  account_rotation_run: '批量轮换凭据',
  account_rotation_status: '读取轮换状态',
  account_token_expiry: '读取 Token 有效期',
  account_task_flags: '读取账号任务开关',
  account_task_flags_set: '保存账号任务开关',
  account_feature_gates: '读取账号功能开关',
  account_feature_gate_platform: '保存平台功能总闸',
  account_feature_gate_account: '保存账号功能开关',
  account_task_effective: '读取账号任务生效状态',
  account_task_board: '读取平台任务开关',
  account_task_board_set: '保存平台任务开关',
  account_task_board_reset: '恢复默认任务开关',
  account_switch: '切换登录',
  account_switch_codebuddy: '切换 CodeBuddy 登录',
  account_codebuddy_targets: '读取 CodeBuddy 登录状态',
  account_uid: '复制账号 UID',
  account_current: '读取当前登录',
  account_add_prepare: '打开客户端登录页',
  account_add_finish: '保存客户端登录并刷新凭据',
  account_open_client: '打开客户端',
  open_external: '打开外部链接',
  open_private_browser: '打开登录页（无痕）',
  hub_snapshot: '读取技能与 MCP',
  hub_skill_import: '导入技能',
  hub_skill_import_many: '批量导入技能',
  hub_skill_import_local: '手动导入技能（本地目录）',
  hub_skill_import_url: '从链接导入技能',
  hub_skill_create: '手动新建技能',
  hub_skill_deploy: '部署技能',
  hub_skill_deploy_many: '批量部署技能',
  hub_skill_remove: '移除技能',
  hub_skill_delete: '统一删除技能',
  hub_skill_delete_many: '批量统一删除技能',
  hub_mcp_import: '导入 MCP',
  hub_mcp_import_url: '从链接导入 MCP',
  hub_mcp_import_local: '从本地文件导入 MCP',
  hub_mcp_deploy: '部署 MCP',
  hub_mcp_deploy_many: '批量部署 MCP',
  hub_mcp_remove: '移除 MCP',
  hub_mcp_delete: '统一删除 MCP',
  hub_mcp_claim: '收录 MCP 到分发库',
  session_scan: '扫描会话',
  session_files_scan: '读取会话存储清单',
  session_files_delete: '删除会话存储条目',
  session_page: '读取会话列表',
  session_preview: '预览会话正文',
  session_running_clients: '检查运行中的客户端',
  session_purge: '彻底删除会话',
  session_keys: '读取全部会话键',
  session_facets: '读取会话筛选值',
  session_pin: '置顶会话',
  session_rename: '重命名会话',
  session_hide: '隐藏会话',
  session_tag_set: '设置会话标签',
  session_tags_of: '读取会话标签',
  session_export: '导出会话正文',
  session_open_body: '打开会话正文目录',
  session_open_client: '打开会话所属客户端',
  session_suggest_titles: '生成会话标题建议',
  activity_overview: '读取猫猫旅行',
  activity_claim: '领取旅行奖励',
  activity_depart: '派出猫猫',
  activity_daily_status: '读取每日活跃',
  activity_pref_set: '保存旅行配置',
  checkin_credits: '刷新积分',
  checkin_refresh: '签到 · 积分',
  checkin_detail: '读取账号详情',
  checkin_run: '签到',
  checkin_batch: '批量签到',
  daily_state: '读取轮询结果',
  daily_run_now: '手动跑一轮轮询',
  zcode_claim_plans: '拉取可领活动',
  zcode_claim_run: '领取活动',
  zcode_state: '读取 ZCode 运行状态',
  zcode_settings: '读取 ZCode 账号库设置',
  zcode_settings_set: '保存 ZCode 账号库设置',
  zcode_capture: '保存 ZCode 当前登录',
  zcode_switch: '切换 ZCode 账号',
  zcode_kill: '关闭 ZCode',
  zcode_quota_refresh: '刷新 ZCode 额度',
  zcode_refresh_eligibility: '刷新 ZCode 活动资格',
  zcode_captcha_config: '读取 ZCode 验证码配置',
  zcode_login_start: 'ZCode 添加账号',
  zcode_login_cancel: '取消 ZCode 添加账号',
  log_query: '查询日志',
  log_span: '读取日志时间范围',
  log_stats: '日志聚合',
  log_context: '查看日志上下文',
  system_health: '读取健康报告',
  platform_capabilities: '读取平台能力',
  platform_features: '读取平台功能开关',
  diagnose_bundle: '导出诊断包',
  update_check: '检查更新',
  config_snapshot_list: '读取配置历史',
  config_snapshot_restore: '回滚配置',
  config_snapshot_clear: '清空配置历史',
  config_get: '读取应用配置',
  network_selfcheck: '网络与档案自检',
  config_set: '保存应用配置',
  credit_claims_recent: '读取最近领取',
  dida_state: '读取滴答清单状态',
  dida_token_set: '保存滴答清单口令',
  dida_token_clear: '清除滴答清单口令',
  dida_task_create: '写入滴答清单任务',
  dida_tasks: '读取滴答清单任务',
  dida_task_update: '更新滴答清单任务',
  dida_task_complete: '完成滴答清单任务',
  dida_task_delete: '删除滴答清单任务',
  dida_task_save: '保存滴答清单任务',
  dida_task_detail: '读取任务详情',
  dida_tasks_completed: '读取已完成任务',
  dida_tasks_undone: '读取全部未完成任务',
  dida_tasks_complete_many: '批量完成任务',
  dida_tasks_move: '移动任务',
  dida_task_assign: '指派负责人',
  dida_task_unassign: '取消指派',
  dida_project_members: '读取清单成员',
  dida_list_options: '读取清单选项',
  dida_project_save: '保存滴答清单',
  dida_snapshot: '刷新滴答全量快照',
  dida_view_get: '读取滴答视图记忆',
  dida_view_set: '保存滴答视图记忆',
  dida_task_reopen: '恢复任务进行中',
  catalog_status: '读取剧集来源状态',
  catalog_refresh: '刷新剧集更新',
  catalog_library: '检索全球作品资料',
  catalog_releases: '读取已确认更新日历',
  catalog_detail: '读取作品详情与评分来源',
  catalog_overview: '读取资料库概览',
  catalog_jobs: '读取采集任务',
  catalog_merge: '合并疑似重复作品',
  catalog_follow_list: '读取我的追剧',
  catalog_follow_set: '设置追剧状态',
  catalog_follow_progress_set: '记录追剧进度',
  catalog_source_set: '配置资料库数据源',
  catalog_retry: '重试资料库采集任务',
  catalog_facets: '读取剧集筛选值',
  catalog_purge_foreign: '清除纯国外作品数据',
  log_export: '导出日志',
  log_clear: '清空日志',
  log_level: '调整日志级别',
  maintenance_space: '读取空间占用',
  maintenance_trash: '读取维护回收站',
  maintenance_purge_trash: '清空维护回收站',
  maintenance_open_data: '打开数据目录',
  schedule_list: '读取定时任务',
  schedule_save: '保存定时任务',
  schedule_delete: '删除定时任务',
  schedule_run: '立即执行定时任务',
  log_ui: '界面日志',
  orders_platforms: '读取订单平台',
  orders_all: '读取全部订单',
  orders_fetch_start: '抓取订单',
  orders_fetch_cancel: '取消抓取订单',
  orders_login_start: '开始订单平台登录',
  orders_login_status: '读取订单登录状态',
  orders_login_cancel: '取消订单平台登录',
  orders_logout: '退出订单平台登录',
  orders_export_columns: '读取订单导出列',
  orders_export: '导出订单',
  orders_clear: '清空订单',
  orders_cache_summary: '读取订单数据概览',
  downloader_analyze: '解析下载链接',
  downloader_start: '开始下载',
  downloader_cancel: '取消下载',
  downloader_retry: '重试下载',
  downloader_remove: '移除下载任务',
  downloader_clear: '清空下载任务',
  downloader_tasks: '读取下载任务',
  downloader_settings_get: '读取下载设置',
  downloader_settings_set: '保存下载设置',
};

/**
 * 会进「执行动作」的动作：**只收改变状态或需要事后追责的**。
 *
 * 读列表、开窗口、复制 UID 这类不记——执行动作是给人扫的，塞满无意义动作
 * 等于没有记录。读失败仍会进日志（见 `logUiFailure`），只是不占执行动作的位置。
 */
const KEY_ACTIONS = new Set<string>([
  'app_quit',
  'account_scan',
  'account_scan_platform',
  'account_add_cookie',
  'doubao_browser_login_start',
  'doubao_browser_login_cancel',
  'account_reauth_start',
  'account_set_enabled',
  'account_set_alias',
  'account_set_note',
  'config_snapshot_clear',
  'config_set',
  'network_selfcheck',
  'account_delete',
  'account_switch',
  'account_switch_codebuddy',
  'account_reorder',
  'model_free_quota_refresh_all',
  'account_add_prepare',
  'account_add_finish',
  'session_scan',
  'session_files_delete',
  'session_purge',
  'session_pin',
  'session_rename',
  'session_hide',
  'session_tag_set',
  'session_export',
  'zcode_claim_run',
  'zcode_refresh_eligibility',
  'zcode_settings_set',
  'zcode_capture',
  'zcode_switch',
  'zcode_kill',
  'zcode_login_start',
  'zcode_login_cancel',
  'hub_skill_import',
  'hub_skill_import_many',
  'hub_skill_import_local',
  'hub_skill_import_url',
  'hub_skill_create',
  'hub_skill_deploy',
  'hub_skill_deploy_many',
  'hub_skill_remove',
  'hub_skill_delete',
  'hub_skill_delete_many',
  'hub_mcp_import',
  'hub_mcp_import_url',
  'hub_mcp_import_local',
  'hub_mcp_deploy',
  'hub_mcp_deploy_many',
  'hub_mcp_remove',
  'hub_mcp_delete',
  'hub_mcp_claim',
  'settings_set',
  'dida_token_set',
  'dida_token_clear',
  'dida_task_create',
  'dida_task_update',
  'dida_task_complete',
  'dida_task_delete',
  'dida_task_save',
  'dida_tasks_complete_many',
  'dida_tasks_move',
  'dida_task_assign',
  'dida_task_unassign',
  'dida_project_save',
  'dida_task_reopen',
  'catalog_refresh',
  'catalog_source_set',
  'catalog_retry',
  'catalog_purge_foreign',
  'log_level',
  'log_export',
  'log_clear',
  'maintenance_purge_trash',
  'schedule_save',
  'schedule_delete',
  'orders_fetch_start',
  'orders_fetch_cancel',
  'orders_login_start',
  'orders_login_cancel',
  'orders_logout',
  'orders_export',
  'orders_clear',
  'downloader_start',
  'downloader_cancel',
  'downloader_retry',
  'downloader_remove',
  'downloader_clear',
  'downloader_settings_set',
]);

/** 这些参数是凭据，进日志前必须打码——执行动作是长期留存的。
 *  `captcha`：阿里云验证码的一次性验证票据，领取活动时要随请求提交，同样不该落进日志。 */
const SECRET_KEY = /token|secret|password|passwd|cookie|credential|code|captcha/i;

/** 单个值、整条详情的上限。日志要能回答「当时到底传了什么」，不是留个占位符。 */
const MAX_VALUE = 160;
const MAX_DETAIL = 900;
const MAX_RESULT = 400;
/** 报错原文单独放宽：排障靠的就是这句原文，截断到看不清等于没记。 */
const MAX_ERROR = 1200;

function clip(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max)}…（共 ${text.length} 字）` : text;
}

/**
 * 失败详情：错误类别 + 参数 + 原文。
 *
 * 只记一句「失败」是没用的——事后要判断「是参数不对、客户端没关、还是网络挂了」，
 * 靠的就是 `kind` 和原文。凭据仍然走 `argsSummary` 打码。
 */
export function failureSummary(error: unknown, args?: unknown): string {
  const parts = [
    `kind=${errKind(error) ?? 'unknown'}`,
    argsSummary(args),
    `原文=${clip(errText(error), MAX_ERROR)}`,
  ];
  return parts.filter(Boolean).join(' · ');
}

/** 值转人读：数组摊开列出来，对象直接 JSON，不再退化成「[N 项]」。 */
function describeValue(value: unknown): string {
  if (Array.isArray(value)) {
    const head = value.slice(0, 8).map((item) => String(item));
    const more = value.length > 8 ? ` …共 ${value.length} 项` : '';
    return `[${head.join(', ')}${more}]`;
  }
  if (value && typeof value === 'object') return JSON.stringify(value);
  return String(value);
}

/** 参数摘要：脱敏 + 摊平。宁可长一点，也别让人对着一串 `[11 项]` 猜。 */
export function argsSummary(args: unknown): string {
  if (!args || typeof args !== 'object') return '';
  const parts: string[] = [];
  for (const [key, value] of Object.entries(args as Record<string, unknown>)) {
    if (value === null || value === undefined || value === '') continue;
    const text = SECRET_KEY.test(key) ? '***' : clip(describeValue(value), MAX_VALUE);
    parts.push(`${key}=${text}`);
  }
  return clip(parts.join(' '), MAX_DETAIL);
}

/** 返回值摘要：成功也要留下「做成了什么」，否则只剩一句「成功」。 */
export function resultSummary(result: unknown): string {
  if (result === undefined || result === null) return '';
  if (typeof result === 'string') return clip(result, MAX_RESULT);
  if (typeof result === 'number' || typeof result === 'boolean') return String(result);
  return clip(JSON.stringify(result), MAX_RESULT);
}

/**
 * 记一条执行动作。**失败也绝不能因为日志把业务带崩**，所以整段吞掉错误。
 *
 * 走独立命令而不是让后端每个命令自己写：命令有几十条，只有前端知道
 * 「用户点了什么、参数是什么、等了多久、回来的是什么」，后端各写各的必然漏。
 */
function logAction(
  cmd: string,
  args: unknown,
  ok: boolean,
  ms: number,
  error?: string,
  result?: unknown,
) {
  if (!KEY_ACTIONS.has(cmd)) return;
  const label = CMD_LABELS[cmd] ?? cmd;
  const detail = [
    label,
    argsSummary(args),
    ok ? resultSummary(result) : `失败：${error ?? '未知错误'}`,
  ]
    .filter(Boolean)
    .join(' · ');
  void call('log_action', { action: cmd, trigger: 'user', ok, ms, detail }).catch(() => {});
}

/**
 * 失败留痕：**所有命令**都要记，不只是关键动作。
 *
 * 失败留痕：**所有命令**都要记，不只是关键动作，统一记 error，
 * 并带上 `action`（哪个命令）与 `evidence`（kind + 原文）——否则界面弹一句 toast
 * 就消失了，事后查不出「刚才那个报错是什么」。
 */
function logUiFailure(cmd: string, error: unknown, args?: unknown) {
  const label = CMD_LABELS[cmd] ?? cmd;
  void call('log_ui', {
    level: 'error',
    action: cmd,
    message: `${label}失败（${cmd}）`,
    evidence: failureSummary(error, args),
  }).catch(() => {});
}

/** 查询入口：失败时抛错（React Query 吃到错误进 error 态），不吞不吐 toast。 */
export async function queryCmd<K extends CmdName>(
  cmd: K,
  ...rest: CmdRest<K>
): Promise<CmdReturn[K]> {
  const [args] = rest;
  try {
    return await call<CmdReturn[K]>(cmd, args as Record<string, unknown> | undefined);
  } catch (e) {
    logUiFailure(cmd, e, args);
    throw e;
  }
}

/** 命令的唯一入口：失败时按 opts 处理（缺省 toast），返回 undefined 与成功值区分。 */
export async function runCmd<K extends CmdName>(
  cmd: K,
  ...rest: CmdRest<K>
): Promise<CmdReturn[K] | undefined> {
  const [args, opts] = rest;
  const started = performance.now();
  try {
    const result = await call<CmdReturn[K]>(cmd, args as Record<string, unknown> | undefined);
    // 成功也要记：用户事后要能回答「我点过什么、它做成了什么」
    logAction(cmd, args, true, Math.round(performance.now() - started), undefined, result);
    return result;
  } catch (e) {
    // 关键动作进「执行动作」，其余至少进日志——两者都不记的话，
    // 用户点完只看到一句 toast，事后没有任何痕迹
    const evidence = failureSummary(e, args);
    if (KEY_ACTIONS.has(cmd)) {
      logAction(cmd, args, false, Math.round(performance.now() - started), evidence);
    } else {
      logUiFailure(cmd, e, args);
    }
    // 正文给人话，证据折进「详情」（P0-2）：日志里仍是同一份全量，两边不会各说一套
    if (opts?.onError) opts.onError(e);
    else toast(errMsg(e, opts?.hint), undefined, evidence);
    return undefined;
  }
}

/** 忙碌态：同一时刻只跑一个动作，key 用来让对应按钮进 loading。 */
export function useBusy() {
  const [busy, setBusy] = useState<string | null>(null);
  const ref = useRef<string | null>(null);
  const run = useCallback(async (key: string, work: () => Promise<void>): Promise<void> => {
    if (ref.current) return;
    ref.current = key;
    setBusy(key);
    try {
      await work();
    } finally {
      ref.current = null;
      setBusy(null);
    }
  }, []);
  return { busy, run };
}
