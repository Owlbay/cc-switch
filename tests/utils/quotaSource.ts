import type { QueryClient } from "@tanstack/react-query";
import type {
  ProviderQuotaSource,
  ProviderQuotaSources,
  QuotaDisplay,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import { providerQuotaSourcesQueryOptions } from "@/lib/query/quotaSource";

/** 后端解析出的额度来源；测试只关心卡片怎么画，仓库键留空。 */
export const quotaSource = (
  display: QuotaDisplay,
  autoQueryMinutes: number | null = null,
): ProviderQuotaSource => ({ key: null, display, autoQueryMinutes });

/**
 * 把一张卡的额度来源放进查询缓存，相当于后端 `get_provider_quota_sources` 已经返回。
 * `source` 为 null 表示后端说这张卡不查额度。
 */
export function seedQuotaSource(
  queryClient: QueryClient,
  appId: AppId,
  providerId: string,
  source: ProviderQuotaSource | null,
) {
  const { queryKey } = providerQuotaSourcesQueryOptions(appId);
  queryClient.setQueryData<ProviderQuotaSources>(queryKey, (current) => ({
    ...current,
    [providerId]: source,
  }));
}
