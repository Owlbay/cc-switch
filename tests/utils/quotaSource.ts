import type { QueryClient } from "@tanstack/react-query";
import type {
  ProviderQuotaSource,
  ProviderQuotaSources,
  QuotaDisplay,
} from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import { providerQuotaSourcesQueryOptions } from "@/lib/query/quotaSource";
import type { Provider } from "@/types";
import fixture from "../config/quotaSources.json";

/**
 * 后端解析出的额度来源；测试只关心卡片怎么画，仓库键留空。`autoQueryMinutes` 是后端给的
 * 定时重查间隔，不传就是 0（不定时重查）。
 */
export const quotaSource = (
  display: QuotaDisplay,
  autoQueryMinutes = 0,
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

/** 夹具里的授权中心状态：都没登录，或每家都有默认账号；`NoAgySwitch` 是不能切 agy 登录的平台。 */
export type QuotaFixtureRuntime = keyof typeof fixture.runtimes;

/**
 * `quota::resolve` 读的那部分卡片数据：两张卡这部分一样，后端解析出的来源就一样。
 * 名字、图标、备注之类不影响来源的字段不比。
 */
function quotaRelevant(provider: Provider) {
  const usage = provider.meta?.usage_script;
  return {
    id: provider.id,
    category: provider.category ?? null,
    settingsConfig: provider.settingsConfig,
    providerType: provider.meta?.providerType ?? null,
    authBinding: provider.meta?.authBinding ?? null,
    githubAccountId: provider.meta?.githubAccountId ?? null,
    usage: usage
      ? {
          enabled: usage.enabled,
          templateType: usage.templateType ?? null,
          autoQueryInterval: usage.autoQueryInterval ?? null,
        }
      : null,
  };
}

/** 键排序后的 JSON：比两份数据是否相同，不看键的先后。 */
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.entries(value)
      .filter(([, item]) => item !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
      .map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`)
      .join(",")}}`;
  }
  return JSON.stringify(value ?? null);
}

const fixtureCards = new Map(
  fixture.cards.map((card) => [
    canonical(quotaRelevant(card.provider as unknown as Provider)),
    card,
  ]),
);

/**
 * 后端对这张卡解析出的额度来源：取自 `tests/config/quotaSources.json`，那是后端测试
 * （`frontend_parity_tests.rs` 的 `quota_sources_match_shared_fixture`）拿同样的卡跑真实的
 * `quota::resolve` 生成的。测试里用到的卡要先加进后端的夹具卡片表（`quota_sources::cards()`），这里不模仿后端的规则。
 */
export function resolvedQuotaSource(
  appId: AppId,
  provider: Provider,
  runtime: QuotaFixtureRuntime = "signedOut",
): ProviderQuotaSource | null {
  const wanted = canonical(quotaRelevant(provider));
  const card = fixtureCards.get(wanted);
  const byRuntime = (
    card?.sources as
      | Record<string, Record<string, ProviderQuotaSource | null>>
      | undefined
  )?.[appId];
  if (!byRuntime || !(runtime in byRuntime)) {
    throw new Error(
      `No resolved quota source for this card under ${appId} (${runtime}) in tests/config/quotaSources.json. ` +
        `Add it to quota_sources::cards() in src-tauri/src/frontend_parity_tests.rs and regenerate with ` +
        `CC_SWITCH_UPDATE_GOLDEN=1 cargo test quota_sources_match_shared_fixture.\n${wanted}`,
    );
  }
  return byRuntime[runtime];
}
