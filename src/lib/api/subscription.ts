import { invoke } from "@tauri-apps/api/core";
import type { QuotaTrigger } from "@/lib/query/quotaPolicy";
import type {
  ClaudeAccountPlan,
  ClaudeAccountQuota,
  QuotaFailureKind,
  SubscriptionQuota,
} from "@/types/subscription";

/** 额度来源键：一份额度快照属于谁（同后端 `QuotaSourceKey`）。 */
export type QuotaSourceKey =
  | { kind: "clientLogin"; app: string }
  | {
      kind: "account";
      service: QuotaAccountService;
      accountId: string;
    }
  | { kind: "provider"; app: string; providerId: string };

/**
 * 登录中心托管账号所属的服务（同后端 `QuotaAccountService`）。取值和后端的对不上时
 * `tests/config/backendConstants.test.ts` 会失败。
 */
export const QUOTA_ACCOUNT_SERVICES = [
  "codex",
  "claude",
  "xai",
  "agy",
  "copilot",
  "kimi",
  "codebuddy",
  "workbuddy",
] as const;

export type QuotaAccountService = (typeof QUOTA_ACCOUNT_SERVICES)[number];

/**
 * 用哪种方式展示这份额度（同后端 `QuotaDisplay`）。`accountId` 是卡上绑定的账号；
 * 为 null 表示没绑，跟授权中心的默认账号。
 */
export type QuotaDisplay =
  | {
      kind: "copilotCli";
      /** 要查的号：卡上绑的，没绑时是 Copilot CLI 当前登录在授权中心里对应的号；定不出为 null */
      accountId: string | null;
      /** 定不出账号时 Copilot CLI 当前登录的用户名（这个号不在授权中心）；CLI 没登录为 null */
      cliLogin: string | null;
    }
  | { kind: "copilot"; accountId: string | null }
  | { kind: "codexAccount"; accountId: string | null }
  | { kind: "xaiAccount"; accountId: string | null }
  | { kind: "workbuddy"; accountId: string | null }
  | { kind: "codebuddy"; accountId: string | null }
  | { kind: "kimi"; accountId: string }
  | { kind: "claudeAccount"; accountId: string }
  | { kind: "agyAccount"; accountId: string }
  | { kind: "clientLogin" }
  | { kind: "script"; multiPlan: boolean };

/** 每种展示方式都要列在这里，多一个少一个都过不了类型检查。 */
const QUOTA_DISPLAY_KIND_TABLE: Record<QuotaDisplay["kind"], true> = {
  copilotCli: true,
  copilot: true,
  codexAccount: true,
  xaiAccount: true,
  workbuddy: true,
  codebuddy: true,
  kimi: true,
  claudeAccount: true,
  agyAccount: true,
  clientLogin: true,
  script: true,
};

/** `QuotaDisplay` 的全部种类；和后端的对不上时 `backendConstants.test.ts` 会失败。 */
export const QUOTA_DISPLAY_KINDS = Object.keys(
  QUOTA_DISPLAY_KIND_TABLE,
) as QuotaDisplay["kind"][];

/** 后端额度仓库里原始结果的形状（同后端 `QuotaShape`）。 */
export const QUOTA_SHAPES = [
  "subscription",
  "script",
  "copilot",
  "codebuddy",
  "workbuddy",
] as const;

export type QuotaShape = (typeof QUOTA_SHAPES)[number];

/** 一张供应商卡的额度来源，由后端 `quota::resolve` 解析（同后端 `QuotaSource`）。 */
export interface ProviderQuotaSource {
  /** 快照在后端仓库里的键；额度属于授权中心的账号、但还定不出是哪个号时为 null */
  key: QuotaSourceKey | null;
  display: QuotaDisplay;
  /** 额度区定时重查的间隔（分钟），后端对每种卡都给出具体数值；0 表示不定时重查 */
  autoQueryMinutes: number;
}

/** 一个应用下 `providerId → 额度来源`；null 表示这张卡不查额度。 */
export type ProviderQuotaSources = Record<string, ProviderQuotaSource | null>;

export interface QuotaEntrySummary {
  key: QuotaSourceKey;
  shape: QuotaShape;
  success: boolean;
  /** 毫秒时间戳；这个键还没成功过为 null */
  lastSuccessAt: number | null;
  lastAttemptAt: number;
  failure: QuotaFailureKind | null;
  /** 这个条目现在还拿不拿来展示：瞬时失败后上一次成功的结果过了展示窗口时为 false */
  shown: boolean;
}

/** 诊断用：一张卡解析到的额度来源（只有分类信息）。 */
export interface QuotaSourceSummary {
  app: string;
  providerId: string;
  /** 额度属于授权中心的账号、但还定不出是哪个号时为 null */
  key: QuotaSourceKey | null;
  /** `QuotaDisplay.kind` */
  displayKind: string;
  /** 这张卡的额度查询打的是不是官方账号接口（「只手动查询额度」只拦这种） */
  officialApi: boolean;
}

/** 后端 `quota_store_snapshot` 的结果。 */
export interface QuotaDiagnostics {
  /** 「只手动查询额度」开关 */
  manualOnly: boolean;
  entries: QuotaEntrySummary[];
  /** 界面上显示着的各应用下，每张查额度的卡解析到的来源 */
  sources: QuotaSourceSummary[];
}

export const subscriptionApi = {
  /**
   * 各额度命令的 `trigger`：`auto` 是界面自己发起的（挂载、定时、聚焦），`manual` 是用户点的
   * 刷新。后端的统一刷新入口据此决定要不要真的去查（「只手动查询额度」、复用窗口）。
   */
  getQuota: (tool: string, trigger: QuotaTrigger): Promise<SubscriptionQuota> =>
    invoke("get_subscription_quota", { tool, trigger }),
  getCodexOauthQuota: (
    accountId: string | null,
    trigger: QuotaTrigger,
  ): Promise<SubscriptionQuota> =>
    invoke("get_codex_oauth_quota", { accountId, trigger }),
  getXaiOauthQuota: (
    accountId: string | null,
    trigger: QuotaTrigger,
  ): Promise<SubscriptionQuota> =>
    invoke("get_xai_oauth_quota", { accountId, trigger }),
  /** 绑了账号的 Claude 官方卡：按那个账号自己的登录查，带上它的套餐 */
  getClaudeAccountQuota: (
    accountId: string,
    trigger: QuotaTrigger,
  ): Promise<ClaudeAccountQuota> =>
    invoke("get_claude_account_quota", { accountId, trigger }),
  /** Claude Code 默认登录的套餐（没绑账号的官方卡显示） */
  getClaudeDefaultPlan: (): Promise<ClaudeAccountPlan | null> =>
    invoke("get_claude_default_plan"),
  getAgyAccountQuota: (
    accountId: string,
    trigger: QuotaTrigger,
  ): Promise<SubscriptionQuota> =>
    invoke("agy_account_quota", { accountId, trigger }),
  /** 只读这个 Antigravity 账号最近一次查到的额度，不读钥匙串、不启动 `agy`。 */
  getAgyAccountLastQuota: (
    accountId: string,
  ): Promise<SubscriptionQuota | null> =>
    invoke("agy_account_last_quota", { accountId }),
  getCodingPlanQuota: (
    baseUrl: string,
    apiKey: string,
    // 火山方舟用账号 AK/SK 签名查询用量；其他供应商不传。
    accessKeyId?: string,
    secretAccessKey?: string,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    codingPlanProvider?: string,
    teamOrganizationId?: string,
    teamProjectId?: string,
  ): Promise<SubscriptionQuota> =>
    invoke("get_coding_plan_quota", {
      baseUrl,
      apiKey,
      accessKeyId,
      secretAccessKey,
      codingPlanProvider,
      teamOrganizationId,
      teamProjectId,
    }),
  getBalance: (
    baseUrl: string,
    apiKey: string,
  ): Promise<import("@/types").UsageResult> =>
    invoke("get_balance", { baseUrl, apiKey }),
  getProviderQuotaSources: (app: string): Promise<ProviderQuotaSources> =>
    invoke("get_provider_quota_sources", { app }),
  /**
   * 诊断用：「只手动查询额度」开没开、后端额度仓库里现在有哪些快照（不带原始结果）、
   * 各卡解析到的额度来源。
   */
  getQuotaStoreSnapshot: (): Promise<QuotaDiagnostics> =>
    invoke("quota_store_snapshot"),
};
