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

/** 额度展示模型现在画成什么（同后端 `QuotaViewStatus`）。 */
export const QUOTA_VIEW_STATUSES = ["lines", "failed", "hidden"] as const;

export type QuotaViewStatus = (typeof QUOTA_VIEW_STATUSES)[number];

/** 合并显示的档（同后端 `TierGroup`）。 */
export const QUOTA_TIER_GROUPS = [
  "fiveHour",
  "weekly",
  "fable",
  "monthly",
  "kimiMonthlyTotal",
  "kimiMonthlyCode",
  "credits",
  "geminiPro",
  "geminiFlash",
  "geminiFlashLite",
  "premium",
  "agyGeminiFiveHour",
  "agyGeminiWeekly",
  "agyThirdPartyFiveHour",
  "agyThirdPartyWeekly",
  "agyArgon",
] as const;

export type QuotaTierGroup = (typeof QUOTA_TIER_GROUPS)[number];

/** GitHub Copilot 的三项额度（同后端 `CopilotItem`）。 */
export const QUOTA_COPILOT_ITEMS = ["premium", "completions", "chat"] as const;

export type QuotaCopilotItem = (typeof QUOTA_COPILOT_ITEMS)[number];

/** 一行额度是什么（同后端 `QuotaLineSubject`）。 */
export type QuotaLineSubject =
  /** 一个周期窗口：属于哪一组、原始档名（`five_hour`、`30_day`…） */
  | { kind: "tier"; group: QuotaTierGroup; tier: string }
  | { kind: "copilot"; item: QuotaCopilotItem }
  /** 脚本结果里的一条（余额、已用、套餐过期） */
  | { kind: "plan"; planName: string | null }
  /** CodeBuddy / WorkBuddy 本周期的套餐积分 */
  | { kind: "credits" }
  /** CodeBuddy / WorkBuddy 的一笔会到期的积分 */
  | { kind: "creditExpiry" }
  /** ChatGPT 订阅买的 Codex Credits 余额 */
  | { kind: "creditsBalance" }
  /** 订阅的额外用量 */
  | { kind: "extraUsage" };

/** 每种行主体都要列在这里，多一个少一个都过不了类型检查。 */
const QUOTA_LINE_SUBJECT_KIND_TABLE: Record<QuotaLineSubject["kind"], true> = {
  tier: true,
  copilot: true,
  plan: true,
  credits: true,
  creditExpiry: true,
  creditsBalance: true,
  extraUsage: true,
};

/** `QuotaLineSubject` 的全部种类；和后端的对不上时 `backendConstants.test.ts` 会失败。 */
export const QUOTA_LINE_SUBJECT_KINDS = Object.keys(
  QUOTA_LINE_SUBJECT_KIND_TABLE,
) as QuotaLineSubject["kind"][];

/** 一行额度的数值（同后端 `QuotaLineValue`）。 */
export type QuotaLineValue =
  /** 按比例：已用百分比（原值）、取整后的剩余百分比；知道数量时带上 */
  | {
      kind: "percent";
      usedPercent: number;
      leftPercent: number;
      used: number | null;
      remaining: number | null;
      total: number | null;
      unit: string | null;
    }
  /** 余额：没有总额可比，欠费时是负数 */
  | { kind: "balance"; remaining: number; unit: string | null }
  | { kind: "used"; used: number; limit: number | null; unit: string | null }
  | { kind: "unlimited"; used: number | null }
  /** 当前套餐不含这一项 */
  | { kind: "notIncluded" }
  /** 套餐已过期 */
  | { kind: "expired" }
  /** 一笔积分和它的到期时刻（毫秒时间戳；不会过期为 null） */
  | { kind: "expiring"; amount: number; expiresAt: number | null };

const QUOTA_LINE_VALUE_KIND_TABLE: Record<QuotaLineValue["kind"], true> = {
  percent: true,
  balance: true,
  used: true,
  unlimited: true,
  notIncluded: true,
  expired: true,
  expiring: true,
};

/** `QuotaLineValue` 的全部种类；和后端的对不上时 `backendConstants.test.ts` 会失败。 */
export const QUOTA_LINE_VALUE_KINDS = Object.keys(
  QUOTA_LINE_VALUE_KIND_TABLE,
) as QuotaLineValue["kind"][];

/** 展示模型里的一行额度（同后端 `QuotaViewLine`）。 */
export interface QuotaViewLine {
  subject: QuotaLineSubject;
  value: QuotaLineValue;
  /** 这一行下次重置的时间（ISO 8601） */
  resetsAt: string | null;
  /** 快用完：还有剩余、但不到警戒线；余额没有比例，不算 */
  almostOut: boolean;
  usedUp: boolean;
  /** 档位行：是不是它那一组里用得最多的；位置紧的展示面每组只画这一档 */
  groupWorst: boolean;
}

/**
 * 一份额度快照的展示模型，与语言无关（同后端 `QuotaPresentation`）：后端把五种原始结果
 * 解释成「要画什么」，展示面只把它写成自己语言的文字。
 */
export interface QuotaPresentation {
  status: QuotaViewStatus;
  shape: QuotaShape;
  /** 要画的行；`status` 不是 `lines` 时为空 */
  lines: QuotaViewLine[];
  /** 最近一次查询的失败；`status` 为 `lines` 时也可能有值（画的是上一次的结果） */
  failure: { kind: QuotaFailureKind; message: string | null } | null;
  planName: string | null;
  /** ChatGPT 订阅存下的额度重置次数 */
  resetCredits: number | null;
  /** 画的这份额度是什么时候查到的（毫秒时间戳） */
  queriedAt: number | null;
  lastSuccessAt: number | null;
  lastAttemptAt: number;
  /** 画的是上一次查到的结果 */
  stale: boolean;
}

/** 后端 `get_quota_view` 的结果：一张卡的展示模型，连同它解析到的来源。 */
export interface QuotaCardView {
  source: QuotaSourceSummary;
  /** 仓库里还没有这张卡的快照（没查过、定不出账号）时为 null */
  view: QuotaPresentation | null;
}

/** 后端 `quota_store_snapshot` 的结果，加上每张卡现在的展示模型。 */
export interface QuotaDiagnosticsReport extends QuotaDiagnostics {
  /** 和 `sources` 一一对应；读不到的那张为 null */
  views?: (QuotaCardView | null)[];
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
  /**
   * 诊断用：「只手动查询额度」开没开、后端额度仓库里现在有哪些快照（不带原始结果）、
   * 各卡解析到的额度来源。
   */
  getQuotaStoreSnapshot: (): Promise<QuotaDiagnostics> =>
    invoke("quota_store_snapshot"),
  /**
   * 一张卡的额度展示模型（与语言无关）。先经后端的统一刷新入口替这张卡刷新一次（守
   * 「只手动查询额度」和复用窗口）；`readOnly` 为真时不刷新，只读后端仓库里现有的快照。
   * 这张卡不查额度时为 null。
   */
  getQuotaView: (
    appId: string,
    providerId: string,
    trigger: QuotaTrigger,
    readOnly = false,
  ): Promise<QuotaCardView | null> =>
    invoke("get_quota_view", {
      appType: appId,
      providerId,
      trigger,
      readOnly,
    }),
};
