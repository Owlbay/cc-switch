import { useRef } from "react";
import {
  queryOptions,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { subscriptionApi } from "@/lib/api/subscription";
import { kimiOAuthApi } from "@/lib/api/kimiOAuth";
import { authApi } from "@/lib/api";
import type { AppId } from "@/lib/api/types";
import type {
  ClaudeAccountPlan,
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";
import type { ManagedAuthProvider, ManagedAuthStatus } from "@/lib/api/auth";
import { appHas } from "@/config/appSpecs";
import {
  managedAuthStatusQuery,
  managedAuthStatusQueryKey,
} from "./managedAuth";
import { resolveDisplayUsage, type LastGoodSnapshot } from "./queries";
import {
  autoRefetchOptions,
  QUOTA_STALE_AFTER_MS,
  quotaQuerySpec,
  staleAfterMs,
  useQuotaQuery,
  type QuotaQueryResult,
} from "./quotaPolicy";
import { extractErrorMessage } from "@/utils/errorUtils";

export const subscriptionKeys = {
  all: ["subscription"] as const,
  quota: (appId: AppId) => [...subscriptionKeys.all, "quota", appId] as const,
};

/**
 * Antigravity 的登录状态。agy 的登录可能在外部终端被 `/logout`、`/login` 换掉，
 * 窗口重新聚焦时跳过 30s staleTime 重读钥匙串，及时同步「agy 在用」徽标。
 */
export const agyAuthStatusQuery = queryOptions<ManagedAuthStatus>({
  ...managedAuthStatusQuery("agy_oauth"),
  refetchOnWindowFocus: "always",
});

function resetAgyNotFoundQuotas(queryClient: QueryClient) {
  // 清掉之前作为非当前号缓存的 not_found：使用 resetQueries 而非 removeQueries，
  // 保留 Query 实例与仍在观察的组件（如自动模式下的绑号官方卡）的订阅连接，
  // 同时把 data 重置为 undefined，便于紧接着的 invalidateQueries 正常重查或进入 manualIdle。
  return queryClient.resetQueries({
    queryKey: ["agy_oauth", "quota"],
    predicate: (query) =>
      (query.state.data as SubscriptionQuota | undefined)?.credentialStatus ===
      "not_found",
  });
}

export async function invalidateAgyQuotaCaches(
  queryClient: QueryClient,
  currentAccountId?: string | null,
) {
  await resetAgyNotFoundQuotas(queryClient);
  const tasks: Promise<void>[] = [
    queryClient.invalidateQueries({ queryKey: subscriptionKeys.quota("agy") }),
    queryClient.invalidateQueries({ queryKey: ["agy_oauth", "last_quota"] }),
  ];
  if (currentAccountId === undefined) {
    tasks.push(
      queryClient.invalidateQueries({ queryKey: ["agy_oauth", "quota"] }),
    );
  } else {
    // 非当前号只标 stale 不触发活跃重查，避免旧当前号在 React 卸载前多查一次 agy_account_quota 读钥匙串。
    tasks.push(
      queryClient.invalidateQueries({
        queryKey: ["agy_oauth", "quota"],
        predicate: (query) => query.queryKey[2] !== currentAccountId,
        refetchType: "none",
      }),
    );
    if (currentAccountId) {
      tasks.push(
        queryClient.invalidateQueries({
          queryKey: ["agy_oauth", "quota", currentAccountId],
        }),
      );
    }
  }
  await Promise.all(tasks);
}

/**
 * Refresh the actual agy login and every Antigravity quota: only the account agy is
 * signed in with can be queried, so a switch changes which one shows live numbers.
 */
export async function invalidateAgyLoginCaches(queryClient: QueryClient) {
  await resetAgyNotFoundQuotas(queryClient);
  // 先刷新当前登录号，再按最新的当前号失效额度缓存。
  await queryClient.invalidateQueries({
    queryKey: agyAuthStatusQuery.queryKey,
  });
  const statusState = queryClient.getQueryState<ManagedAuthStatus>(
    agyAuthStatusQuery.queryKey,
  );
  const currentAccountId =
    statusState && !statusState.isInvalidated
      ? (statusState.data?.default_account_id ?? null)
      : undefined;
  await invalidateAgyQuotaCaches(queryClient, currentAccountId);
}

/**
 * 窗口重新聚焦时同步 Antigravity 登录状态；若用户在外部终端换了号，
 * 同步清理旧的 not_found 并失效额度缓存。
 */
export async function syncAgyLoginOnWindowFocus(queryClient: QueryClient) {
  const previous = queryClient.getQueryData<ManagedAuthStatus>(
    agyAuthStatusQuery.queryKey,
  );
  await queryClient.invalidateQueries({
    queryKey: agyAuthStatusQuery.queryKey,
  });
  const nextState = queryClient.getQueryState<ManagedAuthStatus>(
    agyAuthStatusQuery.queryKey,
  );
  if (
    previous !== undefined &&
    nextState &&
    !nextState.isInvalidated &&
    nextState.data !== undefined &&
    previous.default_account_id !== nextState.data.default_account_id
  ) {
    await invalidateAgyQuotaCaches(
      queryClient,
      nextState.data.default_account_id ?? null,
    );
  }
}

/** Refresh Claude official auth accounts, default plan, and Claude quota caches. */
export async function invalidateClaudeOfficialLoginCaches(
  queryClient: QueryClient,
) {
  void queryClient
    .invalidateQueries({
      queryKey: subscriptionKeys.quota("claude"),
    })
    .catch(() => undefined);
  await Promise.all([
    queryClient.invalidateQueries({
      queryKey: managedAuthStatusQueryKey("claude_official"),
    }),
    queryClient.invalidateQueries({
      queryKey: ["claude_official", "default_plan"],
    }),
  ]);
}

/**
 * Refresh shared quota / default-plan caches when an Auth Center account is
 * removed, logged out, or switched as default.
 */
export async function invalidateManagedAuthQuotaCaches(
  queryClient: QueryClient,
  authProvider: ManagedAuthProvider,
  options?: { accountId?: string; allAccounts?: boolean },
) {
  const statusKeys: Array<readonly unknown[]> = [];
  const quotaKeys: Array<readonly unknown[]> = [];
  const accountId = options?.accountId?.trim();
  const allAccounts = options?.allAccounts === true;

  if (authProvider === "agy_oauth") {
    const resetKeys: Array<readonly unknown[]> = [
      subscriptionKeys.quota("agy"),
    ];
    if (allAccounts) {
      resetKeys.push(["agy_oauth", "quota"], ["agy_oauth", "last_quota"]);
    } else if (accountId) {
      resetKeys.push(
        ["agy_oauth", "quota", accountId],
        ["agy_oauth", "last_quota", accountId],
      );
    }
    void Promise.all(
      resetKeys.map((queryKey) =>
        queryClient.resetQueries({ queryKey }).catch(() => undefined),
      ),
    );
    if (allAccounts) {
      await queryClient.invalidateQueries({
        queryKey: agyAuthStatusQuery.queryKey,
      });
    } else {
      await invalidateAgyLoginCaches(queryClient);
    }
    return;
  }

  if (authProvider === "codex_oauth") {
    quotaKeys.push(["codex_oauth", "quota", "default"]);
    if (allAccounts) {
      quotaKeys.push(["codex_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["codex_oauth", "quota", accountId]);
    }
  } else if (authProvider === "github_copilot") {
    quotaKeys.push(["copilot", "quota", "default"]);
    if (allAccounts) {
      quotaKeys.push(["copilot", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["copilot", "quota", accountId]);
    }
  } else if (authProvider === "xai_oauth") {
    quotaKeys.push(["xai_oauth", "quota", "default"]);
    if (allAccounts) {
      quotaKeys.push(["xai_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["xai_oauth", "quota", accountId]);
    }
  } else if (authProvider === "claude_official") {
    statusKeys.push(["claude_official", "default_plan"]);
    quotaKeys.push(subscriptionKeys.quota("claude"));
    if (allAccounts) {
      quotaKeys.push(["claude_official", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["claude_official", "quota", accountId]);
    }
  } else if (authProvider === "codebuddy_oauth") {
    if (allAccounts) {
      quotaKeys.push(["codebuddy_oauth", "quota"]);
    } else if (accountId) {
      quotaKeys.push(["codebuddy_oauth", "quota", accountId]);
    }
  }

  void Promise.all(
    quotaKeys.map((queryKey) =>
      queryClient.resetQueries({ queryKey }).catch(() => undefined),
    ),
  );
  await Promise.all(
    statusKeys.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
  );
}

/**
 * Grok 的 CLI 登录（~/.grok/auth.json）可能被后端改写之后要重读的缓存：
 * 切到/保存绑了 xAI 账号的 Grok 官方卡会把原登录收进授权中心再换号，
 * 移除/登出 xAI 账号也可能把 CLI 登录换掉。授权中心的 xAI 列表和
 * 没绑号的 Grok 官方卡（查 CLI 当前登录的号）都要重读。
 */
export async function invalidateGrokCliLoginCaches(queryClient: QueryClient) {
  await queryClient.invalidateQueries({
    queryKey: managedAuthStatusQueryKey("xai_oauth"),
  });
  await queryClient.invalidateQueries({
    queryKey: subscriptionKeys.quota("grokbuild"),
  });
}

/**
 * reject 且无可展示值时的失败占位：首次查询就失败（data 为 undefined），或
 * react-query 保留的旧成功已超出 keep-last-good 窗口——合成一个失败结果，让
 * 订阅视图仍渲染「查询失败」+ 刷新按钮，而不是 footer 整体消失、无从手动重查。
 */
const QUERY_REJECTED_PLACEHOLDER: SubscriptionQuota = {
  tool: "",
  credentialStatus: "valid",
  credentialMessage: null,
  success: false,
  tiers: [],
  extraUsage: null,
  error: null,
  queriedAt: null,
};

/**
 * Keep-last-good：与 useUsageQuery 同一策略（resolveDisplayUsage）。
 *
 * 后端对纯传输失败（网络/超时/读体中断）已 reject——react-query 保留上次 data
 * 并触发 retry，但那份 data 是陈旧的：以 `rejected` 标志交给 resolveDisplayUsage
 * 按同一窗口处理（窗口内继续展示，超窗透出失败），与仍以 `Ok(success:false)`
 * 返回的瞬时失败（HTTP 5xx/429）行为一致。确定性失败（过期/鉴权/解析）不掩盖，
 * 立即透出。
 *
 * `scopeKey` 标识查询身份（appId / 绑定的账号 id）：身份变化时丢弃旧快照，
 * 避免用上一个账号的额度掩盖新账号的瞬时失败。
 */
function useQuotaKeepLastGood(
  query: QuotaQueryResult<SubscriptionQuota>,
  scopeKey: string,
) {
  const lastGoodRef = useRef<{
    key: string;
    snap: LastGoodSnapshot<SubscriptionQuota> | null;
  }>({ key: scopeKey, snap: null });
  if (lastGoodRef.current.key !== scopeKey) {
    lastGoodRef.current = { key: scopeKey, snap: null };
  }
  if (query.data === undefined && query.dataUpdatedAt === 0 && !query.isError) {
    lastGoodRef.current.snap = null;
  }
  const { data, lastGood } = resolveDisplayUsage(
    query.data,
    query.dataUpdatedAt,
    lastGoodRef.current.snap,
    Date.now(),
    { rejected: query.isError },
  );
  lastGoodRef.current.snap = lastGood;
  return {
    ...query,
    data:
      data ??
      (query.isError
        ? {
            ...QUERY_REJECTED_PLACEHOLDER,
            error: extractErrorMessage(query.error) || null,
          }
        : undefined),
  };
}

/** 客户端自己的登录的订阅额度是哪条查询。 */
export const subscriptionQuotaQuery = (appId: AppId) =>
  quotaQuerySpec({
    queryKey: subscriptionKeys.quota(appId),
    queryFn: (trigger) => subscriptionApi.getQuota(appId, trigger),
  });

/**
 * 客户端自己的登录的订阅额度。`autoQueryIntervalMinutes` 是后端随额度来源下发的定时重查
 * 间隔（0 表示不定时重查）。
 */
export function useSubscriptionQuota(
  appId: AppId,
  enabled: boolean,
  autoQuery: boolean,
  autoQueryIntervalMinutes: number,
) {
  const query = useQuotaQuery({
    ...subscriptionQuotaQuery(appId),
    enabled: enabled && appHas(appId, "officialSubscription"),
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: staleAfterMs(autoQueryIntervalMinutes),
    retry: 1,
  });

  return useQuotaKeepLastGood(query, appId);
}

export interface UseCodexOauthQuotaOptions {
  enabled?: boolean;
  /** 是否定时重查、窗口聚焦时重取 */
  autoQuery?: boolean;
  /**
   * 定时重查的间隔（分钟），后端随额度来源下发（`autoQueryMinutes`）；0 表示不定时重查。
   * 授权中心的账号行不给：不轮询，缓存旧了才在打开时查（见 `QUOTA_STALE_AFTER_MS`）。
   */
  autoQueryIntervalMinutes?: number;
}

/** 一个 ChatGPT 账号的额度是哪条查询；`null` 是授权中心的默认账号。 */
export const codexOauthQuotaQuery = (accountId: string | null) =>
  quotaQuerySpec({
    queryKey: ["codex_oauth", "quota", accountId ?? "default"],
    queryFn: (trigger) =>
      subscriptionApi.getCodexOauthQuota(accountId, trigger),
  });

/** 一个 xAI 账号的额度是哪条查询；`null` 是授权中心的默认账号。 */
export const xaiOauthQuotaQuery = (accountId: string | null) =>
  quotaQuerySpec({
    queryKey: ["xai_oauth", "quota", accountId ?? "default"],
    queryFn: (trigger) => subscriptionApi.getXaiOauthQuota(accountId, trigger),
  });

/** 一个 Antigravity 账号的额度是哪条查询。 */
export const agyAccountQuotaQuery = (accountId: string) =>
  quotaQuerySpec({
    queryKey: ["agy_oauth", "quota", accountId],
    queryFn: (trigger) =>
      subscriptionApi.getAgyAccountQuota(accountId, trigger),
  });

/** 一个 Kimi 官方账号的额度是哪条查询。 */
export const kimiAccountQuotaQuery = (accountId: string) =>
  quotaQuerySpec({
    queryKey: ["kimi_oauth", "quota", accountId],
    queryFn: (trigger) => kimiOAuthApi.quota(accountId, trigger),
  });

/**
 * Codex OAuth（ChatGPT Plus/Pro 反代）订阅额度，按 cc-switch 自管的 ChatGPT 账号 ID 查：
 * 数据走自管的 OAuth token，不是 Codex CLI 的 ~/.codex/auth.json。绑了这个账号的供应商卡片
 * 和授权中心的账号行用同一个 query key，共享一份请求缓存。
 * accountId 为 null 时用 "default" 占位，后端回落到默认账号。
 */
export function useCodexOauthQuotaByAccountId(
  accountId: string | null,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  const query = useQuotaQuery({
    ...codexOauthQuotaQuery(accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: staleAfterMs(autoQueryIntervalMinutes),
    retry: 1,
  });

  return useQuotaKeepLastGood(query, accountId ?? "default");
}

/**
 * xAI OAuth（SuperGrok 反代）订阅额度，按 cc-switch 自管的 xAI 账号 ID 查：数据走自管的
 * xAI OAuth token，不是 Grok CLI 的 ~/.grok/auth.json；后端复用同一个 grok.com 账单端点，
 * 因此与 Grok Build 分区的官方订阅显示同一份额度。卡片和授权中心的账号行共用缓存。
 */
export function useXaiOauthQuotaByAccountId(
  accountId: string | null,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  const query = useQuotaQuery({
    ...xaiOauthQuotaQuery(accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: staleAfterMs(autoQueryIntervalMinutes),
    retry: 1,
  });

  return useQuotaKeepLastGood(query, accountId ?? "default");
}

/**
 * Antigravity 账号的剩余额度（按账号 ID）。agy 当前登着的号问 agy 的 `/usage`，
 * 别的号返回切走前最后一次查到的（没有时为 not_found）。
 * 授权中心逐个账号、以及绑了这个账号的官方卡共用同一份缓存。
 */
export function useAgyAccountQuota(
  accountId: string,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  const query = useQuotaQuery({
    ...agyAccountQuotaQuery(accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    // 缓存里如果是之前作为非当前号拿到的 not_found，成为当前号重新挂载时立刻重查，不等 5 分钟。
    staleTime: (current) =>
      current.state.data?.credentialStatus === "not_found"
        ? 0
        : QUOTA_STALE_AFTER_MS,
    // 每次查都要冷启动一次 agy（~7–10s，超时 30s），失败/超时不自动重试以免翻倍耗时
    retry: false,
  });

  return useQuotaKeepLastGood(query, accountId);
}

/**
 * 只读 Antigravity 账号本地保存的上次额度快照（不读钥匙串、不启动 `agy`），
 * 供授权中心非当前账号展示切走前的历史额度，不受手动查询开关限制。
 */
export function useAgyAccountLastQuota(accountId: string, enabled = true) {
  return useQuery({
    queryKey: ["agy_oauth", "last_quota", accountId],
    queryFn: () => subscriptionApi.getAgyAccountLastQuota(accountId),
    enabled: Boolean(accountId) && enabled,
    staleTime: 0,
    refetchOnWindowFocus: false,
    retry: false,
  });
}

/**
 * Kimi 官方账号的剩余额度（按授权中心账号 ID，也就是它的供应商 ID）。
 * 令牌快过期时后端会拿 Kimi 同款文件锁续期；授权中心那一行和官方卡共用同一份缓存。
 */
export function useKimiAccountQuota(
  accountId: string,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  const query = useQuotaQuery({
    ...kimiAccountQuotaQuery(accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: QUOTA_STALE_AFTER_MS,
    retry: 1,
  });

  return useQuotaKeepLastGood(query, accountId);
}

/** CodeBuddy 额度查询的语言：后端按它给套餐名，只分中文 / 英文 */
export function codebuddyQuotaLang(language: string | undefined): "zh" | "en" {
  return language?.toLowerCase().startsWith("zh") ? "zh" : "en";
}

/**
 * CodeBuddy 账号的套餐与积分（按授权中心账号 ID，用该账号副本里的令牌只读查询）。
 * 自动发起的查询后端 5 分钟内用上一次的结果；`refresh()` 与授权中心「全部刷新」是用户点的
 * 刷新，后端每次都重查。
 */
export function useCodebuddyAccountQuota(
  accountId: string | null,
  lang: string,
) {
  const query = useQuotaQuery({
    queryKey: ["codebuddy_oauth", "quota", accountId, lang],
    queryFn: (trigger) =>
      authApi.codebuddyAccountQuota(accountId!, lang, trigger),
    // 卡上绑的号已不在授权中心或要重新登录时传 null：不查
    enabled: Boolean(accountId),
    staleTime: QUOTA_STALE_AFTER_MS,
    refetchOnWindowFocus: false,
    retry: 1,
  });
  return { ...query, refresh: query.refetch };
}

/** 一个 Claude 官方账号的额度是哪条查询（查到后顺带同步账号列表里的套餐）。 */
export const claudeAccountQuotaQuery = (
  queryClient: QueryClient,
  accountId: string,
) =>
  quotaQuerySpec<ClaudeAccountQuota>({
    queryKey: ["claude_official", "quota", accountId],
    queryFn: async (trigger) => {
      const quota = await subscriptionApi.getClaudeAccountQuota(
        accountId,
        trigger,
      );
      refreshAccountsOnPlanChange(queryClient, accountId, quota.plan);
      return quota;
    },
  });

/**
 * 绑了账号的 Claude 官方卡额度（按账号查）：在用的号读默认登录，没在用的读它自己的账号目录。
 * 令牌过期时后端会在那个目录里跑一次 `claude -p /usage`（Claude Code 自己刷新），可能要几秒。
 */
export function useClaudeAccountQuota(
  accountId: string,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 0,
  } = options;
  const queryClient = useQueryClient();
  const query = useQuotaQuery<ClaudeAccountQuota>({
    ...claudeAccountQuotaQuery(queryClient, accountId),
    enabled,
    ...autoRefetchOptions(autoQuery, autoQueryIntervalMinutes),
    staleTime: QUOTA_STALE_AFTER_MS,
    retry: 1,
  });

  return useQuotaKeepLastGood(query, accountId);
}

/**
 * 查额度时后端顺手把凭据里的套餐记进了账号；和账号列表里的不一样（升级 / 降级过）时重新拉
 * 列表，卡片副标题和授权中心显示的套餐就跟着变。
 */
function refreshAccountsOnPlanChange(
  queryClient: QueryClient,
  accountId: string,
  plan: ClaudeAccountPlan | null | undefined,
) {
  if (!plan?.subscriptionType) return;
  const statusKey = ["managed-auth-status", "claude_official"];
  const account = queryClient
    .getQueryData<ManagedAuthStatus>(statusKey)
    ?.accounts.find((item) => item.id === accountId);
  if (!account) return;
  if (
    (account.plan ?? null) !== plan.subscriptionType ||
    (account.rate_limit_tier ?? null) !== (plan.rateLimitTier ?? null)
  ) {
    void queryClient.invalidateQueries({ queryKey: statusKey });
  }
}

/**
 * Claude Code 默认登录的套餐（没绑账号的官方卡显示）。默认登录会随切卡、在 Claude Code 里
 * 重新登录而变，所以不久存，回到窗口时重读。
 */
export function useClaudeDefaultPlan(enabled: boolean) {
  return useQuery({
    queryKey: ["claude_official", "default_plan"],
    queryFn: () => subscriptionApi.getClaudeDefaultPlan(),
    enabled,
    staleTime: 60 * 1000,
    refetchOnWindowFocus: true,
    retry: false,
  });
}
