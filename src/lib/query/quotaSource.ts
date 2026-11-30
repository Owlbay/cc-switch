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

const QUOTA_SOURCES = "quotaSources";
/** 额度来源查询失败后自动重试的次数上限。 */
const QUOTA_SOURCES_RETRIES = 3;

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
  // 来源没到，整页卡片都没有额度区：失败了多试几次（间隔递增），再不行由
  // `useQuotaSourceSync` 在控制台记一次
  retry: QUOTA_SOURCES_RETRIES,
});

/**
 * 这张卡的额度来源，后端解析好的：额度区按哪种方式展示、套餐读哪份缓存都看它（见额度登记表）。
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

/**
 * 这张卡的额度来源还没返回：首次加载中，或来源查询一直失败。这期间卡片上依赖来源的判断
 * 先按卡自身的信息回退（见 `isCopilotProxyCard`）。
 */
export function useQuotaSourcePending(appId: AppId, providerId: string) {
  const { data: resolved } = useQuery({
    ...providerQuotaSourcesQueryOptions(appId),
    select: (sources) => providerId in sources,
  });
  return resolved !== true;
}

/** 所有应用的额度来源都重新解析（授权中心的账号、默认账号变了）。 */
export function invalidateProviderQuotaSources(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    predicate: (query) => isQuotaSourcesQuery(query.queryKey),
  });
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

const isQuotaSourcesQuery = (queryKey: QueryKey) =>
  queryKey[0] === "providers" && queryKey[2] === QUOTA_SOURCES;

/**
 * 授权中心的账号、默认账号，或 Copilot CLI 的登录变了：没绑号的卡跟的是默认账号，额度来源
 * 要重新解析。这些状态各有各的刷新入口（登录、移除、设默认、轮询、回到窗口），这里统一盯
 * 它们的查询结果，变了就让额度来源失效。
 *
 * 额度来源自己的查询重试完仍然失败时，在控制台记一次（每个应用到下次成功为止只记一次）：
 * 这时卡片没有额度区，也没有别的提示。
 */
export function useQuotaSourceSync() {
  const queryClient = useQueryClient();
  useEffect(() => {
    const cache = queryClient.getQueryCache();
    const seen = new Map<string, string>();
    const reportedFailures = new Set<string>();
    for (const query of cache.getAll()) {
      const signature = accountsSignature(query.queryKey, query.state.data);
      if (signature !== null && query.state.data !== undefined) {
        seen.set(query.queryHash, signature);
      }
    }
    return cache.subscribe((event) => {
      if (event.type !== "updated") return;
      if (isQuotaSourcesQuery(event.query.queryKey)) {
        const { queryHash, queryKey } = event.query;
        if (event.action.type === "success") {
          reportedFailures.delete(queryHash);
        } else if (
          event.action.type === "error" &&
          !reportedFailures.has(queryHash)
        ) {
          reportedFailures.add(queryHash);
          console.error(
            `[Quota] failed to resolve quota sources for ${String(queryKey[1])}; provider cards show no quota until it succeeds`,
            event.action.error,
          );
        }
        return;
      }
      if (event.action.type !== "success") return;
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
