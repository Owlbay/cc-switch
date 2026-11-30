import {
  copilotGetUsage,
  copilotGetUsageForAccount,
  type CopilotUsageResponse,
  type QuotaDetail,
} from "@/lib/api/copilot";
import type { QuotaTier } from "@/types/subscription";
import {
  autoRefetchOptions,
  QUOTA_STALE_AFTER_MS,
  quotaQuerySpec,
  useQuotaQuery,
} from "./quotaPolicy";

/** 一项 Copilot 额度，带上次数：面板只画百分比，总额写进悬停说明 */
export interface CopilotQuotaTier extends QuotaTier {
  name: CopilotQuotaKind;
  remaining: number;
  entitlement: number;
  /** false：当前计划不含这一项（Free 的 Credits），不是用完了 */
  included: boolean;
}

export type CopilotQuotaKind = "premium" | "completions" | "chat";

export interface CopilotQuota {
  success: boolean;
  /** 套餐名（Free / Pro / Pro+ / Max …），认不出时为 null */
  plan: string | null;
  resetDate: string | null;
  tiers: CopilotQuotaTier[];
  error: string | null;
  queriedAt: number | null;
}

/**
 * 套餐名，照 VS Code 的认法（chatEntitlementService）：先看 SKU 认出 Free、学生，其余看
 * copilot_plan。Free 的 copilot_plan 也是 `individual`，所以没有 SKU 时不把它当 Pro。
 */
export function copilotPlanLabel(
  sku: string | null | undefined,
  plan: string | null | undefined,
): string | null {
  if (sku === "free_limited_copilot") return "Free";
  if (sku === "free_educational_quota") return "Student";
  switch (plan) {
    case "individual":
      return sku ? "Pro" : null;
    case "individual_pro":
      return "Pro+";
    case "individual_max":
      return "Max";
    case "individual_edu":
      return "Student";
    case "business":
      return "Business";
    case "enterprise":
      return "Enterprise";
    default:
      return null;
  }
}

/** Copilot 账号额度在查询缓存里的键；没指定账号（跟授权中心的默认账号）用 `"default"`。 */
export const copilotQuotaKey = (accountId: string | null) =>
  ["copilot", "quota", accountId ?? "default"] as const;

/**
 * GitHub 的原始用量 → 界面画的三项额度。命令返回的和后端事件里带的是同一种原始用量，
 * 都经这里转。
 */
export function copilotQuotaFromUsage(
  usage: CopilotUsageResponse,
  queriedAt: number,
): CopilotQuota {
  const snapshots = usage.quota_snapshots;
  // 付费计划的补全、聊天标成 unlimited，不显示；Free 的补全、聊天有每月上限，要显示。
  // Free 没有 Credits（has_quota=false、总额 0）：留一行写「不含」，免得两个号的行对不上
  const entries: [CopilotQuotaKind, QuotaDetail | undefined][] = [
    ["premium", snapshots.premium_interactions],
    ["completions", snapshots.completions],
    ["chat", snapshots.chat],
  ];
  const tiers = entries.flatMap(([name, detail]): CopilotQuotaTier[] => {
    if (!detail || detail.unlimited) return [];
    const base = {
      name,
      resetsAt: usage.quota_reset_date,
      remaining: detail.remaining,
      entitlement: detail.entitlement,
    };
    if (detail.has_quota === false) {
      return [{ ...base, utilization: 0, included: false }];
    }
    if (detail.entitlement <= 0) return [];
    return [
      {
        ...base,
        utilization:
          ((detail.entitlement - detail.remaining) / detail.entitlement) * 100,
        included: true,
      },
    ];
  });

  return {
    success: true,
    plan: copilotPlanLabel(usage.access_type_sku, usage.copilot_plan),
    resetDate: usage.quota_reset_date,
    tiers,
    error: null,
    queriedAt,
  };
}

/** 一个 GitHub 账号的 Copilot 额度是哪条查询；`null` 是授权中心的默认账号。 */
export const copilotQuotaQuery = (accountId: string | null) =>
  quotaQuerySpec<CopilotQuota>({
    queryKey: copilotQuotaKey(accountId),
    queryFn: async (trigger) => {
      const usage = accountId
        ? await copilotGetUsageForAccount(accountId, trigger)
        : await copilotGetUsage(trigger);
      return copilotQuotaFromUsage(usage, Date.now());
    },
  });

export interface UseCopilotQuotaOptions {
  enabled?: boolean;
  /** 是否定时重查、窗口聚焦时重取 */
  autoQuery?: boolean;
  /** 定时重查的间隔（分钟），后端随额度来源下发；0 表示不定时重查 */
  autoQueryIntervalMinutes?: number;
}

/**
 * 一个 GitHub 账号的 Copilot 额度（三项额度各带重置时间）。和其它官方账号额度一样经
 * `useQuotaQuery` 发请求、经后端的统一刷新入口取数；托盘替同一个账号查到的结果由
 * `useUsageCacheBridge` 写进同一条缓存。
 */
export function useCopilotQuota(
  accountId: string | null,
  options: UseCopilotQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  return useQuotaQuery<CopilotQuota>({
    ...copilotQuotaQuery(accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: QUOTA_STALE_AFTER_MS,
    retry: 1,
  });
}
