import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import type { QuotaSourceKey } from "@/lib/api/subscription";
import type { UsageResult } from "@/types";
import type {
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";
import { usageKeys } from "@/lib/query/usage";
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
  | {
      kind: "subscription";
      key?: QuotaSourceKey;
      appType?: AppId | null;
      data: SubscriptionQuota;
    }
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

function syncSubscription(
  queryClient: QueryClient,
  key: QuotaSourceKey,
  data: SubscriptionQuota,
) {
  const write = (queryKey: readonly unknown[]) =>
    queryClient.setQueryData<SubscriptionQuota>(queryKey, (previous) =>
      keepPlanName(data, previous),
    );
  if (key.kind === "clientLogin") {
    write(subscriptionKeys.quota(key.app as AppId));
    return;
  }
  if (key.kind !== "account") return;
  // 账号额度在界面查询缓存里的键和登记表里的一致
  const entry = accountQuotaRegistration(key.service);
  if (!entry) return;
  const { keyPrefix, defaultAccountOf } = entry.account;
  if (key.service === "claude") {
    // 这条缓存的结果带着账号的套餐：额度换新的，套餐留着
    queryClient.setQueryData<ClaudeAccountQuota>(
      [...keyPrefix, key.accountId],
      (previous) => ({ ...keepPlanName(data, previous), plan: previous?.plan }),
    );
    return;
  }
  write([...keyPrefix, key.accountId]);
  // 没绑账号、跟着默认账号走的卡用的是 "default" 这条缓存
  if (!defaultAccountOf) return;
  const status = queryClient.getQueryData<ManagedAuthStatus>(
    managedAuthStatusQueryKey(defaultAccountOf),
  );
  if (status?.default_account_id === key.accountId) {
    write([...keyPrefix, "default"]);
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
      // 旧形状的通知只带应用：客户端自己的登录
      const key: QuotaSourceKey | undefined =
        payload.key ??
        (payload.appType
          ? { kind: "clientLogin", app: payload.appType }
          : undefined);
      if (key) syncSubscription(queryClient, key, payload.data);
    }
  });
}
