import { useEffect } from "react";
import {
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import {
  subscriptionApi,
  type ProviderQuotaSource,
  type ProviderQuotaSources,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import type { CopilotQuota } from "./copilot";
import { subscriptionKeys } from "./subscription";

const QUOTA_SOURCES = "quotaSources";

/**
 * 一个应用下每张卡的额度来源。放在 ["providers", appId] 前缀下：增删改供应商、换绑账号、
 * 切换时随列表一起失效；授权中心的账号变化由 `useQuotaSourceSync` 另外失效。
 */
export const providerQuotaSourcesQueryOptions = (appId: AppId) => ({
  queryKey: ["providers", appId, QUOTA_SOURCES] as const,
  queryFn: (): Promise<ProviderQuotaSources> =>
    subscriptionApi.getProviderQuotaSources(appId),
  staleTime: 30_000,
  // 和供应商列表一样一直留在缓存里：切回这个应用时额度区和卡片同一帧出现
  gcTime: Infinity,
});

/**
 * 这张卡的额度来源，后端解析好的：额度区用哪个组件、套餐读哪份缓存都看它。
 * 还没查到、或这张卡不查额度时为 null（额度区不显示）。
 */
export function useProviderQuotaSource(
  appId: AppId,
  providerId: string,
): ProviderQuotaSource | null {
  const { data } = useQuery({
    ...providerQuotaSourcesQueryOptions(appId),
    select: (sources) => sources[providerId] ?? null,
  });
  return data ?? null;
}

/** 所有应用的额度来源都重新解析（授权中心的账号、默认账号变了）。 */
export function invalidateProviderQuotaSources(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    predicate: (query) =>
      query.queryKey[0] === "providers" && query.queryKey[2] === QUOTA_SOURCES,
  });
}

const copilotPlan = (data: unknown) => (data as CopilotQuota).plan;

/**
 * 副标题末尾的套餐读哪个额度查询的缓存（键和各额度组件用的一致）；没有套餐可读时为 null。
 * Claude 默认登录的套餐另有来源，不在这里。
 */
export function quotaPlanQuery(
  appId: AppId,
  source: ProviderQuotaSource | null,
): { queryKey: QueryKey; pick?: (data: unknown) => string | null } | null {
  const display = source?.display;
  switch (display?.kind) {
    case "copilot":
      return {
        queryKey: ["copilot", "quota", display.accountId ?? "default"],
        pick: copilotPlan,
      };
    case "codexAccount":
      return {
        queryKey: ["codex_oauth", "quota", display.accountId ?? "default"],
      };
    case "xaiAccount":
      return {
        queryKey: ["xai_oauth", "quota", display.accountId ?? "default"],
      };
    case "kimi":
      return { queryKey: ["kimi_oauth", "quota", display.accountId] };
    case "agyAccount":
      return { queryKey: ["agy_oauth", "quota", display.accountId] };
    case "clientLogin":
      return appId === "claude"
        ? null
        : { queryKey: subscriptionKeys.quota(appId) };
    default:
      return null;
  }
}

/** 授权中心一个服务的账号状态里，会改变额度来源的部分：有哪些号、默认是哪个。 */
function accountsSignature(queryKey: QueryKey, data: unknown): string | null {
  if (queryKey[0] === "managed-auth-status") {
    const status = data as ManagedAuthStatus | undefined;
    const ids = (status?.accounts ?? []).map((account) => account.id).sort();
    return JSON.stringify([status?.default_account_id ?? null, ids]);
  }
  // Copilot CLI 当前登录的账号：没绑号的 Copilot CLI 官方卡跟着它
  if (queryKey[0] === "copilot" && queryKey[1] === "cli-signed-in-account") {
    return JSON.stringify(
      (data as { accountId?: string | null } | null | undefined)?.accountId ??
        null,
    );
  }
  return null;
}

/**
 * 授权中心的账号、默认账号，或 Copilot CLI 的登录变了：没绑号的卡跟的是默认账号，额度来源
 * 要重新解析。这些状态各有各的刷新入口（登录、移除、设默认、轮询、回到窗口），这里统一盯
 * 它们的查询结果，变了就让额度来源失效。
 */
export function useQuotaSourceSync() {
  const queryClient = useQueryClient();
  useEffect(() => {
    const cache = queryClient.getQueryCache();
    const seen = new Map<string, string>();
    for (const query of cache.getAll()) {
      const signature = accountsSignature(query.queryKey, query.state.data);
      if (signature !== null && query.state.data !== undefined) {
        seen.set(query.queryHash, signature);
      }
    }
    return cache.subscribe((event) => {
      if (event.type !== "updated" || event.action.type !== "success") return;
      const { query } = event;
      const signature = accountsSignature(query.queryKey, query.state.data);
      if (signature === null) return;
      const previous = seen.get(query.queryHash);
      seen.set(query.queryHash, signature);
      // 第一次读到不算变化：额度来源本来就是按当时的账号解析的
      if (previous !== undefined && previous !== signature) {
        void invalidateProviderQuotaSources(queryClient);
      }
    });
  }, [queryClient]);
}
