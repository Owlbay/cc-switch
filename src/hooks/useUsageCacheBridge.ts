import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import type { CopilotQuotaSnapshot } from "@/lib/api/copilot";
import type { QuotaSourceKey } from "@/lib/api/subscription";
import type { UsageResult } from "@/types";
import type {
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";
import { usageKeys } from "@/lib/query/usage";
import { copilotQuotaFromUsage, type CopilotQuota } from "@/lib/query/copilot";
import { subscriptionKeys } from "@/lib/query/subscription";
import { managedAuthStatusQueryKey } from "@/lib/query/managedAuth";
import { accountQuotaRegistration } from "@/components/quota/quotaRegistry";
import { useTauriEvent } from "./useTauriEvent";

/**
 * 后端额度仓库写入后的通知。`kind` 是结果的形状，`key` 是它在仓库里的来源键；脚本形状的
 * 结果界面按（应用，供应商）缓存，所以另带是替哪张卡查的。没经仓库的脚本结果不带 `key`。
 */
type UsageCacheUpdatedPayload =
  | {
      kind: "script";
      key?: QuotaSourceKey;
      appType?: AppId | null;
      providerId?: string | null;
      data: UsageResult;
    }
  | { kind: "subscription"; key: QuotaSourceKey; data: SubscriptionQuota }
  | { kind: "copilot"; key: QuotaSourceKey; data: CopilotQuotaSnapshot }
  // CodeBuddy、WorkBuddy 不在托盘里，只有界面自己的查询会写它们的键：结果已经随命令返回
  | { kind: "codebuddy" | "workbuddy"; key?: QuotaSourceKey; data: unknown };

/**
 * 托盘替界面查的时候不问套餐名（少一次请求）：新结果没带、缓存里那份有，就留着缓存里的。
 */
function keepPlanName<T extends SubscriptionQuota>(
  data: SubscriptionQuota,
  previous: T | undefined,
): SubscriptionQuota {
  return data.success && data.planName == null && previous?.planName
    ? { ...data, planName: previous.planName }
    : data;
}

/**
 * 一个账号键在界面查询缓存里对应的键（和登记表里的一致）：按账号 id 的那条；这个号是授权
 * 中心的默认账号时，没绑账号、跟着默认账号走的卡用的 "default" 那条也算。
 */
function accountQueryKeys(
  queryClient: QueryClient,
  key: Extract<QuotaSourceKey, { kind: "account" }>,
): (readonly unknown[])[] {
  const entry = accountQuotaRegistration(key.service);
  if (!entry) return [];
  const { keyPrefix, defaultAccountOf } = entry.account;
  const keys: (readonly unknown[])[] = [[...keyPrefix, key.accountId]];
  if (defaultAccountOf) {
    const status = queryClient.getQueryData<ManagedAuthStatus>(
      managedAuthStatusQueryKey(defaultAccountOf),
    );
    if (status?.default_account_id === key.accountId) {
      keys.push([...keyPrefix, "default"]);
    }
  }
  return keys;
}

function syncSubscription(
  queryClient: QueryClient,
  key: QuotaSourceKey,
  data: SubscriptionQuota,
) {
  if (key.kind === "clientLogin") {
    queryClient.setQueryData<SubscriptionQuota>(
      subscriptionKeys.quota(key.app as AppId),
      (previous) => keepPlanName(data, previous),
    );
    return;
  }
  if (key.kind !== "account") return;
  for (const queryKey of accountQueryKeys(queryClient, key)) {
    if (key.service === "claude") {
      // 这条缓存的结果带着账号的套餐：额度换新的，套餐留着
      queryClient.setQueryData<ClaudeAccountQuota>(queryKey, (previous) => ({
        ...keepPlanName(data, previous),
        plan: previous?.plan,
      }));
    } else {
      queryClient.setQueryData<SubscriptionQuota>(queryKey, (previous) =>
        keepPlanName(data, previous),
      );
    }
  }
}

/**
 * Copilot 账号的原始用量 → `useCopilotQuota` 用的那条缓存（卡片、授权中心的账号行共用）。
 * 没查到的通知不写：查询命令对没查到一律报错，界面留着上一次查到的，这里和它保持一致。
 */
function syncCopilot(
  queryClient: QueryClient,
  key: QuotaSourceKey,
  data: CopilotQuotaSnapshot,
) {
  if (key.kind !== "account" || !data.usage) return;
  const quota = copilotQuotaFromUsage(data.usage, data.queriedAt ?? Date.now());
  for (const queryKey of accountQueryKeys(queryClient, key)) {
    queryClient.setQueryData<CopilotQuota>(queryKey, quota);
  }
}

/**
 * 后端额度仓库写入后会 emit `usage-cache-updated`，本 hook 按来源键把 payload 同步到
 * React Query 缓存，让托盘触发的刷新（不经前端）也能立刻反映到主界面，避免
 * React Query 与 Rust 侧两份缓存各自为战。
 */
export function useUsageCacheBridge() {
  const queryClient = useQueryClient();

  useTauriEvent<UsageCacheUpdatedPayload>("usage-cache-updated", (payload) => {
    if (payload.kind === "script") {
      if (!payload.providerId || !payload.appType) return;
      queryClient.setQueryData<UsageResult>(
        usageKeys.script(payload.providerId, payload.appType),
        payload.data,
      );
    } else if (payload.kind === "subscription") {
      syncSubscription(queryClient, payload.key, payload.data);
    } else if (payload.kind === "copilot") {
      syncCopilot(queryClient, payload.key, payload.data);
    }
  });
}
