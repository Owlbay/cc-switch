import { invoke } from "@tauri-apps/api/core";
import type {
  ClaudeAccountPlan,
  ClaudeAccountQuota,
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

export type QuotaAccountService =
  | "codex"
  | "claude"
  | "xai"
  | "agy"
  | "copilot"
  | "kimi"
  | "codebuddy"
  | "workbuddy";

/**
 * 用哪种方式展示这份额度（同后端 `QuotaDisplay`）。`accountId` 是卡上绑定的账号；
 * 为 null 表示没绑，跟授权中心的默认账号。
 */
export type QuotaDisplay =
  | { kind: "copilotCli" }
  | { kind: "copilot"; accountId: string | null }
  | { kind: "codexAccount"; accountId: string | null }
  | { kind: "xaiAccount"; accountId: string | null }
  | { kind: "workbuddy" }
  | { kind: "codebuddy"; accountId: string | null }
  | { kind: "kimi"; accountId: string }
  | { kind: "claudeAccount"; accountId: string }
  | { kind: "agyAccount"; accountId: string }
  | { kind: "clientLogin" }
  | { kind: "script"; multiPlan: boolean };

/** 一张供应商卡的额度来源，由后端 `quota::resolve` 解析（同后端 `QuotaSource`）。 */
export interface ProviderQuotaSource {
  /** 快照在后端仓库里的键；额度属于授权中心的账号、但还定不出是哪个号时为 null */
  key: QuotaSourceKey | null;
  display: QuotaDisplay;
  /** 传给额度组件的自动查询间隔（分钟）；null 表示用组件自己的默认 */
  autoQueryMinutes: number | null;
}

/** 一个应用下 `providerId → 额度来源`；null 表示这张卡不查额度。 */
export type ProviderQuotaSources = Record<string, ProviderQuotaSource | null>;

export type QuotaFailureKind =
  | "loginExpired"
  | "tokenRefreshPending"
  | "noCredentials"
  | "configError"
  | "transient"
  | "unavailable";

export interface QuotaEntrySummary {
  key: QuotaSourceKey;
  shape: "subscription" | "script";
  success: boolean;
  /** 毫秒时间戳；这个键还没成功过为 null */
  lastSuccessAt: number | null;
  lastAttemptAt: number;
  failure: QuotaFailureKind | null;
}

export const subscriptionApi = {
  getQuota: (tool: string): Promise<SubscriptionQuota> =>
    invoke("get_subscription_quota", { tool }),
  getCodexOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_codex_oauth_quota", { accountId }),
  getXaiOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_xai_oauth_quota", { accountId }),
  /** 绑了账号的 Claude 官方卡：按那个账号自己的登录查，带上它的套餐 */
  getClaudeAccountQuota: (accountId: string): Promise<ClaudeAccountQuota> =>
    invoke("get_claude_account_quota", { accountId }),
  /** Claude Code 默认登录的套餐（没绑账号的官方卡显示） */
  getClaudeDefaultPlan: (): Promise<ClaudeAccountPlan | null> =>
    invoke("get_claude_default_plan"),
  getAgyAccountQuota: (accountId: string): Promise<SubscriptionQuota> =>
    invoke("agy_account_quota", { accountId }),
  /** 只读本地保存的 Antigravity 额度快照，不读钥匙串、不启动 `agy`。 */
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
  /** 诊断用：后端额度仓库里现在有哪些快照（不带原始结果）。 */
  getQuotaStoreSnapshot: (): Promise<QuotaEntrySummary[]> =>
    invoke("quota_store_snapshot"),
};
