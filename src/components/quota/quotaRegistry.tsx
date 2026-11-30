import { useEffect, type ReactNode } from "react";
import {
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { Provider, UsageResult } from "@/types";
import type { AppId } from "@/lib/api/types";
import type {
  ProviderQuotaSource,
  QuotaAccountService,
  QuotaDisplay as QuotaSourceDisplay,
} from "@/lib/api/subscription";
import {
  authGetStatus,
  type ManagedAuthProvider,
  type ManagedAuthStatus,
} from "@/lib/api/auth";
import { kimiOAuthApi } from "@/lib/api/kimiOAuth";
import { toast } from "@/lib/toast";
import { useQuotaPlansByKey, type PlanPicker } from "@/lib/query/accountPlans";
import {
  copilotQuotaKey,
  copilotQuotaQuery,
  useCopilotQuota,
  type CopilotQuota,
} from "@/lib/query/copilot";
import { scriptUsageQuery } from "@/lib/query/queries";
import {
  fetchQuotaManually,
  type QuotaQuerySpec,
} from "@/lib/query/quotaPolicy";
import { managedAuthStatusQuery } from "@/lib/query/managedAuth";
import {
  agyAccountQuotaQuery,
  agyAuthStatusQuery,
  claudeAccountQuotaQuery,
  codebuddyQuotaLang,
  codexOauthQuotaQuery,
  kimiAccountQuotaQuery,
  subscriptionKeys,
  subscriptionQuotaQuery,
  xaiOauthQuotaQuery,
  useAgyAccountLastQuota,
  useAgyAccountQuota,
  useClaudeAccountQuota,
  useCodebuddyAccountQuota,
  useCodexOauthQuotaByAccountId,
  useKimiAccountQuota,
  useSubscriptionQuota,
  useXaiOauthQuotaByAccountId,
} from "@/lib/query/subscription";
import type { SubscriptionQuota } from "@/types/subscription";
import { extractErrorMessage } from "@/utils/errorUtils";
import { formatUsageDataSummary } from "@/utils/usageDisplay";
import CopilotCliQuotaFooter from "@/components/CopilotCliQuotaFooter";
import UsageFooter from "@/components/UsageFooter";
import { KIMI_OAUTH_STATUS_KEY } from "@/components/providers/forms/hooks/useKimiOAuth";
import {
  useWorkBuddyAccountQuota,
  WORKBUDDY_QUOTA_KEY,
} from "@/components/providers/workbuddyQuota";
import type {
  QuotaKind,
  QuotaQueryState,
  QuotaView,
  QuotaViewContext,
} from "./quotaView";
import {
  codebuddyQuotaView,
  copilotQuotaView,
  subscriptionQuotaView,
  workbuddyQuotaView,
} from "./quotaViews";

/**
 * 前端额度登记表：后端下发的展示种类（`QuotaDisplay.kind`）→ 怎么查、怎么转成额度行、
 * 套餐名从哪读。供应商卡片的额度区、授权中心的账号额度列、「全部刷新」、副标题里的套餐都从
 * 这里取，不各自按服务分支。
 *
 * 接入一个数据能归一成 SubscriptionQuota 的新服务：在 {@link QUOTA_REGISTRY} 加一条，转行
 * 函数用 {@link subscriptionQuotaView}，不用写展示代码。后端新增了种类而这里没登记时
 * typecheck 报错。
 */

type DisplayOf = {
  [D in QuotaSourceDisplay as D["kind"]]: D;
};

/** 卡片额度区交给登记表条目的参数。 */
export interface QuotaCardArgs<K extends QuotaKind = QuotaKind> {
  appId: AppId;
  provider: Provider;
  /** 后端解析好的展示方式；绑定的账号在里面 */
  display: DisplayOf[K];
  /** 是否为当前激活的供应商 */
  isCurrent: boolean;
  /** 后端解析出的定时重查间隔（分钟）；0 表示不定时重查 */
  autoQueryMinutes: number;
}

/** 用量配置弹窗「测试」交给登记表条目的参数。 */
export interface QuotaTestArgs<K extends QuotaKind = QuotaKind> {
  appId: AppId;
  provider: Provider;
  display: DisplayOf[K];
}

/** 「测试」的结果：查到了给一句摘要，没查到给原因（没有原因时为 null）。 */
export type QuotaTestOutcome =
  | { ok: true; summary: string }
  | { ok: false; reason: string | null };

interface QuotaTestContext {
  t: TFunction;
  queryClient: QueryClient;
  /** 按另一种展示方式去查（`renderAs` 的对应物） */
  testAs(display: QuotaSourceDisplay): Promise<QuotaTestOutcome>;
}

/**
 * 用户在用量配置弹窗里点「测试」：发的是卡片上这条额度查询（同一个键、同一条命令，带
 * `manual`），结果写进卡片读的那条缓存。
 */
type QuotaTest<K extends QuotaKind> = (
  args: QuotaTestArgs<K>,
  ctx: QuotaTestContext,
) => Promise<QuotaTestOutcome>;

/** 这种额度在授权中心按账号怎么查。 */
interface QuotaAccountBinding<TData> {
  /** 账号额度查询的缓存键前缀，账号 id 紧跟其后；要和查询 hook 用的键一致 */
  keyPrefix: readonly string[];
  /**
   * 没绑账号的卡用 `"default"` 当账号 id、跟着授权中心这个服务的默认账号走时，写这个服务
   * （后端替默认账号查到新结果时，「default」那条缓存也要跟着换）
   */
  defaultAccountOf?: ManagedAuthProvider;
  /** 键里账号 id 后面还带的部分（CodeBuddy 的套餐名分语言） */
  keySuffix?(language: string): readonly unknown[];
  /** 账号行的查询：打开页面时查一次，不轮询 */
  useQuota(accountId: string): QuotaQueryState<TData>;
  /** 明确不是当前登录的账号时改用的只读查询（Antigravity 只能查 agy 登着的号） */
  useInactiveQuota?(accountId: string): QuotaQueryState<TData>;
  /** 「全部刷新」要不要重查这个号；不给就都查 */
  refreshable?(queryClient: QueryClient, accountId: string): boolean;
}

/** 走通用额度区的条目：查询 hook + 转行函数 + 取套餐名。 */
interface StandardQuota<K extends QuotaKind, TData = unknown> {
  /** 卡片上的查询 */
  useCardQuota(args: QuotaCardArgs<K>): QuotaQueryState<TData>;
  /** 转成要画的额度行 */
  toView(ctx: QuotaViewContext, data: TData): QuotaView;
  /** 套餐名在数据里的位置；不给读 `planName` */
  pickPlan?(data: TData): string | null | undefined;
  /** 卡片副标题末尾跟套餐时，读哪个查询的缓存（和 `useCardQuota` 用的键一致）；不跟套餐就不给 */
  cardPlanKey?(
    args: Pick<QuotaCardArgs<K>, "appId" | "display">,
  ): QueryKey | null;
  /** 用量配置弹窗的「测试」；入口不对这种卡开放的不给 */
  test?(
    args: QuotaTestArgs<K>,
    ctx: QuotaTestContext,
  ): Promise<QuotaTestOutcome>;
  account?: QuotaAccountBinding<TData>;
}

type AccountQuota<K extends QuotaKind, TData = unknown> = StandardQuota<
  K,
  TData
> & { account: QuotaAccountBinding<TData> };

/**
 * 自定义渲染的条目：交互和通用额度区差得远、硬并只会让通用组件多出分支的才用。
 * `renderAs` 按另一种展示方式画通用额度区（Copilot CLI 定下账号后按 Copilot 账号画）。
 */
interface CustomQuota<K extends QuotaKind> {
  renderCard(
    args: QuotaCardArgs<K>,
    renderAs: (display: QuotaSourceDisplay) => ReactNode,
  ): ReactNode;
  /** 用量配置弹窗的「测试」 */
  test?(
    args: QuotaTestArgs<K>,
    ctx: QuotaTestContext,
  ): Promise<QuotaTestOutcome>;
}

export type QuotaRegistration<K extends QuotaKind = QuotaKind> =
  | StandardQuota<K>
  | CustomQuota<K>;

const standard = <K extends QuotaKind, TData>(
  _kind: K,
  entry: StandardQuota<K, TData>,
): StandardQuota<K> => entry;

const withAccount = <K extends QuotaKind, TData>(
  _kind: K,
  entry: AccountQuota<K, TData>,
): AccountQuota<K> => entry;

const custom = <K extends QuotaKind>(
  _kind: K,
  entry: CustomQuota<K>,
): CustomQuota<K> => entry;

/** 查询结果自带 `queriedAt` 的额度 hook（SubscriptionQuota、Copilot）→ 归一后的结果。 */
function quotaState<TData extends { queriedAt: number | null }>(query: {
  data: TData | undefined;
  isFetching: boolean;
  refetch: () => unknown;
  manualIdle: boolean;
}): QuotaQueryState<TData> {
  return {
    data: query.data,
    loading: query.isFetching,
    refetch: query.refetch,
    manualIdle: query.manualIdle,
    queriedAt: query.data?.queriedAt ?? null,
  };
}

/** 「测试」发卡片上的那条查询：`specOf` 给出查询，`outcome` 把结果说成一句话。 */
const queryTest =
  <K extends QuotaKind, TData>(
    specOf: (
      args: QuotaTestArgs<K>,
      queryClient: QueryClient,
    ) => QuotaQuerySpec<TData>,
    outcome: (data: TData, t: TFunction) => QuotaTestOutcome,
  ): QuotaTest<K> =>
  async (args, { queryClient, t }) =>
    outcome(
      await fetchQuotaManually(queryClient, specOf(args, queryClient)),
      t,
    );

/** 订阅额度的「测试」摘要：各档已用百分比。 */
function subscriptionTestOutcome(quota: SubscriptionQuota): QuotaTestOutcome {
  if (!quota.success || quota.tiers.length === 0) {
    return { ok: false, reason: quota.error ?? null };
  }
  return {
    ok: true,
    summary: quota.tiers
      .map((tier) => `${tier.name}: ${Math.round(tier.utilization)}%`)
      .join(","),
  };
}

/** Copilot 额度的「测试」摘要：套餐、Premium 剩余次数、重置日期。 */
function copilotTestOutcome(
  quota: CopilotQuota,
  t: TFunction,
): QuotaTestOutcome {
  if (!quota.success) return { ok: false, reason: quota.error ?? null };
  const premium =
    quota.tiers.find((tier) => tier.name === "premium") ?? quota.tiers[0];
  const parts = [
    quota.plan ? `[${quota.plan}]` : null,
    premium
      ? `${t("usage.remaining")} ${premium.remaining}/${premium.entitlement}`
      : null,
    quota.resetDate
      ? `(${t("usageScript.resetDate")}: ${quota.resetDate})`
      : null,
  ];
  return { ok: true, summary: parts.filter(Boolean).join(" ") };
}

/** 脚本额度的「测试」摘要：各套餐一句。 */
function scriptTestOutcome(
  result: UsageResult | null,
  t: TFunction,
): QuotaTestOutcome {
  if (!result?.success || !result.data || result.data.length === 0) {
    return { ok: false, reason: result?.error ?? null };
  }
  return {
    ok: true,
    summary: result.data
      .map((plan) =>
        formatUsageDataSummary(plan, {
          invalid: t("usage.invalid"),
          remaining: t("usage.remaining"),
          used: t("usage.used"),
        }),
      )
      .join(","),
  };
}

/** 正在用的那张卡按后端给的间隔定时重查；间隔为 0 就不定时重查。 */
function autoQueryOptions({
  isCurrent,
  autoQueryMinutes,
}: Pick<QuotaCardArgs, "isCurrent" | "autoQueryMinutes">) {
  return {
    enabled: true,
    autoQuery: isCurrent && autoQueryMinutes > 0,
    autoQueryIntervalMinutes: autoQueryMinutes,
  };
}

/** 授权中心的账号行：打开页面时查一次，不轮询。 */
const ACCOUNT_QUERY = { enabled: true, autoQuery: false } as const;

/** 按账号查、数据就是 SubscriptionQuota 的服务：账号行的查询只是 hook 不同。 */
const accountQuery =
  <TData extends SubscriptionQuota>(
    useQuota: (
      accountId: string,
      options: typeof ACCOUNT_QUERY,
    ) => Parameters<typeof quotaState<TData>>[0],
  ) =>
  (accountId: string) =>
    quotaState(useQuota(accountId, ACCOUNT_QUERY));

/**
 * 绑了授权中心账号的 Antigravity 官方卡：这个号不是 agy 现在登着的号时，显示切走前最后一次
 * 查到的（没有就不显示）；这时点刷新只会读回同一份旧结果，另外提示只能查 agy 当前登着的号。
 */
function useAgyCardQuota(args: QuotaCardArgs<"agyAccount">) {
  const { t } = useTranslation();
  const accountId = args.display.accountId;
  // 和授权中心共用同一份账号状态缓存：default_account_id 就是 agy 现在登着的号
  const { data: authStatus } = useQuery<ManagedAuthStatus>({
    queryKey: ["managed-auth-status", "agy_oauth"],
    queryFn: () => authGetStatus("agy_oauth"),
    staleTime: 30000,
  });
  const notCurrent =
    authStatus != null && authStatus.default_account_id !== accountId;
  const query = useAgyAccountQuota(accountId, autoQueryOptions(args));
  return {
    ...quotaState(query),
    refetch: () => {
      // 手动查询模式下第一次点仍要读回切走前的结果，所以照常查、原样返回（额度列靠它判断成败），只是另外说明
      const result = query.refetch();
      if (notCurrent) {
        toast.info(
          t("authCenter.agy.quotaRefreshNotCurrent", {
            defaultValue:
              "agy 只能查当前登着的号的额度，这里显示的是切走前最后一次查到的。切到这个号后再刷新。",
          }),
        );
      }
      return result;
    },
  };
}

/**
 * 授权中心里不是 agy 当前登着的 Antigravity 账号：纯本地只读切走前保存的快照（不读钥匙串、
 * 不起 agy），↻ 置灰禁用，从没查到过时提示切过去才能查。
 */
function useAgyInactiveAccountQuota(
  accountId: string,
): QuotaQueryState<SubscriptionQuota> {
  const { t } = useTranslation();
  const { data: quota, isPending } = useAgyAccountLastQuota(accountId);
  const snapshot = quota?.success ? quota : undefined;
  return {
    data: snapshot,
    loading: false,
    refetch: () => {},
    manualIdle: false,
    queriedAt: snapshot?.queriedAt ?? null,
    emptyNote: isPending
      ? undefined
      : t("authCenter.agy.quotaNotCurrent", {
          defaultValue: "切到这个号后才能查额度",
        }),
    refreshDisabled: true,
    refreshHint: t("authCenter.agy.quotaRefreshDisabledHint", {
      defaultValue: "切到这个号后才能查最新额度",
    }),
  };
}

/**
 * Kimi 官方账号卡：每张卡就是一个账号。卡片名里的昵称来自账号身份缓存，而缓存要查过账号
 * 状态才有；没进过授权中心时这里顺带查一次，查到昵称后重新拉供应商列表，卡片就能显示是哪个号。
 */
function useKimiCardQuota(args: QuotaCardArgs<"kimi">) {
  const { display, provider } = args;
  const queryClient = useQueryClient();
  const accountId = display.accountId;
  const query = useKimiAccountQuota(accountId, autoQueryOptions(args));
  const { data: status } = useQuery({
    queryKey: KIMI_OAUTH_STATUS_KEY,
    queryFn: kimiOAuthApi.status,
    staleTime: 5 * 60_000,
  });
  const nickname = status?.accounts.find(
    (account) => account.id === accountId,
  )?.nickname;
  const name = provider.name;
  useEffect(() => {
    if (nickname && name && !name.includes(nickname)) {
      void queryClient.invalidateQueries({ queryKey: ["providers", "kimi"] });
    }
  }, [nickname, name, queryClient]);
  return quotaState(query);
}

/**
 * CodeBuddy 官方登录卡：查卡片绑定的那个号（不用先切号）。号已不在授权中心、或要重新登录时
 * 不查也不显示。
 */
function useCodebuddyCardQuota({ display }: QuotaCardArgs<"codebuddy">) {
  const { data: status } = useQuery(managedAuthStatusQuery("codebuddy_oauth"));
  const account = display.accountId
    ? status?.accounts.find((item) => item.id === display.accountId)
    : undefined;
  const usable = account && !account.requires_reauth ? account.id : null;
  const state = useCodebuddyQuotaState(usable);
  return usable ? state : { ...state, data: undefined, manualIdle: false };
}

function useCodebuddyQuotaState(accountId: string | null) {
  const { t, i18n } = useTranslation();
  const query = useCodebuddyAccountQuota(
    accountId,
    codebuddyQuotaLang(i18n.language),
  );
  return {
    data: query.data,
    loading: query.isFetching,
    refetch: query.refresh,
    manualIdle: query.manualIdle,
    queriedAt: query.data?.queriedAt ?? null,
    failure:
      accountId && query.isError
        ? extractErrorMessage(query.error) || t("subscription.queryFailed")
        : undefined,
  };
}

/** 展开时登录过期提示里的 CLI 命令名：Grok 的命令是 `grok` 而非 appId */
const cliCommand = (appId: AppId | undefined) =>
  appId === "grokbuild" ? "grok" : appId;

export const QUOTA_REGISTRY = {
  // GitHub Copilot CLI 官方卡：查哪个号由后端定（卡上绑的，或 CLI 当前登录的）。定不下来时
  // 说明原因、↻ 重读的是 CLI 登录而不是额度，所以自己画；定下来后按 Copilot 账号画
  copilotCli: custom("copilotCli", {
    renderCard: ({ appId, display }, renderAs) => (
      <CopilotCliQuotaFooter
        appId={appId}
        display={display}
        renderAccount={(accountId) => renderAs({ kind: "copilot", accountId })}
      />
    ),
    test: async ({ display }, { t, testAs }) => {
      if (display.accountId) {
        return testAs({ kind: "copilot", accountId: display.accountId });
      }
      return {
        ok: false,
        reason: display.cliLogin
          ? t("copilot.quota.accountNotInAuthCenter", {
              login: display.cliLogin,
            })
          : t("copilot.quota.notSignedIn"),
      };
    },
  }),

  copilot: withAccount("copilot", {
    useCardQuota: (args) =>
      quotaState(
        useCopilotQuota(args.display.accountId, autoQueryOptions(args)),
      ),
    toView: copilotQuotaView,
    pickPlan: (quota) => quota.plan,
    cardPlanKey: ({ display }) => copilotQuotaKey(display.accountId),
    test: queryTest(
      ({ display }) => copilotQuotaQuery(display.accountId),
      copilotTestOutcome,
    ),
    account: {
      keyPrefix: ["copilot", "quota"],
      defaultAccountOf: "github_copilot",
      useQuota: (accountId) => {
        const { t } = useTranslation();
        const query = useCopilotQuota(accountId, ACCOUNT_QUERY);
        return {
          ...quotaState(query),
          failure: query.isError
            ? extractErrorMessage(query.error) || t("subscription.queryFailed")
            : undefined,
        };
      },
    },
  }),

  // Codex OAuth（ChatGPT Plus/Pro 反代）：CC Switch 自管的 OAuth token，不是 Codex CLI 的登录
  codexAccount: withAccount("codexAccount", {
    useCardQuota: (args) =>
      quotaState(
        useCodexOauthQuotaByAccountId(
          args.display.accountId,
          autoQueryOptions(args),
        ),
      ),
    toView: subscriptionQuotaView,
    cardPlanKey: ({ display }) => [
      "codex_oauth",
      "quota",
      display.accountId ?? "default",
    ],
    test: queryTest(
      ({ display }) => codexOauthQuotaQuery(display.accountId),
      subscriptionTestOutcome,
    ),
    account: {
      keyPrefix: ["codex_oauth", "quota"],
      defaultAccountOf: "codex_oauth",
      useQuota: accountQuery(useCodexOauthQuotaByAccountId),
    },
  }),

  // xAI OAuth（SuperGrok 反代）：和 Grok Build 的官方订阅查同一个账单端点
  xaiAccount: withAccount("xaiAccount", {
    useCardQuota: (args) =>
      quotaState(
        useXaiOauthQuotaByAccountId(
          args.display.accountId,
          autoQueryOptions(args),
        ),
      ),
    toView: subscriptionQuotaView,
    cardPlanKey: ({ display }) => [
      "xai_oauth",
      "quota",
      display.accountId ?? "default",
    ],
    test: queryTest(
      ({ display }) => xaiOauthQuotaQuery(display.accountId),
      subscriptionTestOutcome,
    ),
    account: {
      keyPrefix: ["xai_oauth", "quota"],
      defaultAccountOf: "xai_oauth",
      useQuota: accountQuery(useXaiOauthQuotaByAccountId),
    },
  }),

  // WorkBuddy 官方登录卡：按卡上绑定的账号查（只有 WorkBuddy 运行时当前账号能刷新），
  // 没在运行或不是当前账号时显示上次结果和更新时间
  workbuddy: withAccount("workbuddy", {
    useCardQuota: ({ display, autoQueryMinutes }) => {
      const query = useWorkBuddyAccountQuota(display.accountId, {
        autoRefreshMinutes: autoQueryMinutes,
      });
      return {
        data: query.data,
        loading: query.isFetching,
        refetch: query.refresh,
        manualIdle: query.manualIdle,
        queriedAt: query.data?.snapshot?.queriedAt ?? null,
      };
    },
    toView: workbuddyQuotaView,
    pickPlan: (quota) => quota.snapshot?.planName,
    account: {
      keyPrefix: WORKBUDDY_QUOTA_KEY,
      useQuota: (accountId) => {
        const { t } = useTranslation();
        const query = useWorkBuddyAccountQuota(accountId);
        return {
          data: query.data,
          loading: query.isFetching,
          refetch: query.refresh,
          manualIdle: query.manualIdle,
          queriedAt: query.data?.snapshot?.queriedAt ?? null,
          failure: query.isError
            ? extractErrorMessage(query.error) ||
              t("workbuddy.quota.unavailable")
            : undefined,
        };
      },
    },
  }),

  codebuddy: withAccount("codebuddy", {
    useCardQuota: useCodebuddyCardQuota,
    toView: codebuddyQuotaView,
    account: {
      keyPrefix: ["codebuddy_oauth", "quota"],
      keySuffix: (language) => [codebuddyQuotaLang(language)],
      useQuota: useCodebuddyQuotaState,
    },
  }),

  kimi: withAccount("kimi", {
    useCardQuota: useKimiCardQuota,
    toView: (ctx, quota: SubscriptionQuota) => {
      // 没订阅 Kimi Code 的号，额度接口返回空对象：查成功但一档都没有
      const emptyText = ctx.t("kimi.oauth.noSubscription");
      const view = subscriptionQuotaView(ctx, quota, {
        expiredHintTool: "kimi",
        emptyText: ctx.surface === "account" ? undefined : emptyText,
      });
      return !view && ctx.surface === "account" && quota.success
        ? { kind: "note", text: emptyText }
        : view;
    },
    cardPlanKey: ({ display }) => ["kimi_oauth", "quota", display.accountId],
    test: queryTest(
      ({ display }) => kimiAccountQuotaQuery(display.accountId),
      subscriptionTestOutcome,
    ),
    account: {
      keyPrefix: ["kimi_oauth", "quota"],
      useQuota: accountQuery(useKimiAccountQuota),
    },
  }),

  // 绑了账号的 Claude 官方卡：每张卡按自己的号查，不只是正在用的那张。
  // 套餐由副标题的账号行自己写，这里不给 cardPlanKey
  claudeAccount: withAccount("claudeAccount", {
    useCardQuota: (args) => {
      const { autoQuery, autoQueryIntervalMinutes } = autoQueryOptions(args);
      return quotaState(
        useClaudeAccountQuota(args.display.accountId, {
          autoQuery,
          autoQueryIntervalMinutes,
        }),
      );
    },
    toView: (ctx, quota: SubscriptionQuota) =>
      subscriptionQuotaView(ctx, quota, { expiredHintTool: "claude" }),
    test: queryTest(
      ({ display }, queryClient) =>
        claudeAccountQuotaQuery(queryClient, display.accountId),
      subscriptionTestOutcome,
    ),
    account: {
      keyPrefix: ["claude_official", "quota"],
      useQuota: accountQuery(useClaudeAccountQuota),
    },
  }),

  agyAccount: withAccount("agyAccount", {
    useCardQuota: useAgyCardQuota,
    toView: (ctx, quota: SubscriptionQuota) =>
      subscriptionQuotaView(ctx, quota, { expiredHintTool: "agy" }),
    cardPlanKey: ({ display }) => ["agy_oauth", "quota", display.accountId],
    test: queryTest(
      ({ display }) => agyAccountQuotaQuery(display.accountId),
      subscriptionTestOutcome,
    ),
    account: {
      keyPrefix: ["agy_oauth", "quota"],
      useQuota: accountQuery(useAgyAccountQuota),
      useInactiveQuota: useAgyInactiveAccountQuota,
      // 登录状态已知时，非当前号直接跳过，免得多读钥匙串
      refreshable: (queryClient, accountId) => {
        const status = queryClient.getQueryData<ManagedAuthStatus>(
          agyAuthStatusQuery.queryKey,
        );
        return !status || status.default_account_id === accountId;
      },
    },
  }),

  // 客户端自己的登录（CLI 凭据）：只有正在用的那张卡显示
  clientLogin: standard("clientLogin", {
    useCardQuota: ({ appId, isCurrent, autoQueryMinutes }) => {
      const state = quotaState(
        useSubscriptionQuota(
          appId,
          isCurrent,
          isCurrent && autoQueryMinutes > 0,
          autoQueryMinutes,
        ),
      );
      return isCurrent
        ? state
        : { ...state, data: undefined, manualIdle: false };
    },
    toView: (ctx, quota: SubscriptionQuota) =>
      subscriptionQuotaView(ctx, quota, {
        expiredHintTool: cliCommand(ctx.appId),
      }),
    // Claude 默认登录的套餐另有来源（凭据里的订阅类型），不读额度缓存
    cardPlanKey: ({ appId }) =>
      appId === "claude" ? null : subscriptionKeys.quota(appId),
    test: queryTest(
      ({ appId }) => subscriptionQuotaQuery(appId),
      subscriptionTestOutcome,
    ),
  }),

  // 第三方余额 / 套餐 / 自定义脚本：结果是 UsageResult，有自己的模板和多套餐展开
  script: custom("script", {
    renderCard: ({ provider, appId }) => (
      <UsageFooter
        provider={provider}
        providerId={provider.id}
        appId={appId}
        usageEnabled={true}
        inline={true}
      />
    ),
    // 卡上存着官方模板的第三方卡：照卡片走脚本查询路径（后端按存的模板取数）
    test: queryTest(
      ({ provider, appId }) => scriptUsageQuery(provider.id, appId),
      scriptTestOutcome,
    ),
  }),
} satisfies { [K in QuotaKind]: QuotaRegistration<K> };

const warnedUnknown = new Set<string>();

/** 后端下发了登记表里没有的种类（前后端版本对不上）：只在控制台说一次，界面不为它崩。 */
function warnUnknown(what: string, value: string) {
  const mark = `${what}:${value}`;
  if (warnedUnknown.has(mark)) return;
  warnedUnknown.add(mark);
  console.warn(`[Quota] unknown ${what} "${value}": its quota is not shown`);
}

const hasOwn = (table: object, key: string) =>
  Object.prototype.hasOwnProperty.call(table, key);

/**
 * 一种展示方式登记的条目。`kind` 来自后端；登记表里没有时返回 undefined，调用方不显示
 * 这份额度，卡片和列表照常渲染。
 */
export function quotaRegistration(kind: string): QuotaRegistration | undefined {
  if (!hasOwn(QUOTA_REGISTRY, kind)) {
    warnUnknown("display kind", kind);
    return undefined;
  }
  return QUOTA_REGISTRY[kind as QuotaKind];
}

/** 授权中心的账号服务（后端 `QuotaAccountService`）各自登记在哪种展示方式下。 */
const ACCOUNT_QUOTA_KIND = {
  codex: "codexAccount",
  claude: "claudeAccount",
  xai: "xaiAccount",
  agy: "agyAccount",
  copilot: "copilot",
  kimi: "kimi",
  codebuddy: "codebuddy",
  workbuddy: "workbuddy",
} as const satisfies Record<QuotaAccountService, QuotaKind>;

/**
 * 一个账号服务登记的条目（查询、转行、取套餐）。`service` 也会来自后端的事件；没登记的
 * 返回 undefined，调用方不显示、不同步这份额度。
 */
export function accountQuotaRegistration(
  service: string,
): AccountQuota<QuotaKind> | undefined {
  if (!hasOwn(ACCOUNT_QUOTA_KIND, service)) {
    warnUnknown("account service", service);
    return undefined;
  }
  return QUOTA_REGISTRY[ACCOUNT_QUOTA_KIND[service as QuotaAccountService]];
}

const ACCOUNT_BINDINGS: QuotaAccountBinding<unknown>[] = (
  Object.keys(ACCOUNT_QUOTA_KIND) as QuotaAccountService[]
).map((service) => QUOTA_REGISTRY[ACCOUNT_QUOTA_KIND[service]].account);

function accountBindingOf(
  queryKey: QueryKey,
): QuotaAccountBinding<unknown> | undefined {
  return ACCOUNT_BINDINGS.find(({ keyPrefix }) =>
    keyPrefix.every((part, index) => queryKey[index] === part),
  );
}

/** 这个查询是不是某个授权中心账号的额度（「全部刷新」按它找要重查的）。 */
export function isAccountQuotaQueryKey(queryKey: QueryKey): boolean {
  return accountBindingOf(queryKey) !== undefined;
}

/** 「全部刷新」要不要重查这条账号额度：没定下账号的不查，各服务另有限制的照它的。 */
export function isRefreshableAccountQuota(
  queryKey: QueryKey,
  queryClient: QueryClient,
): boolean {
  const binding = accountBindingOf(queryKey);
  if (!binding) return false;
  const accountId = queryKey[binding.keyPrefix.length];
  if (typeof accountId !== "string" || !accountId) return false;
  return binding.refreshable?.(queryClient, accountId) ?? true;
}

/**
 * 用量配置弹窗的「测试」：按后端下发的来源，发卡片上那条额度查询。`source` 为 null（这张
 * 卡没有可测的来源）或这种额度没登记「测试」时，结果是没有原因的失败。取数报错原样抛出。
 */
export async function runCardQuotaTest(
  queryClient: QueryClient,
  t: TFunction,
  args: {
    appId: AppId;
    provider: Provider;
    source: ProviderQuotaSource | null;
  },
): Promise<QuotaTestOutcome> {
  const testAs = async (
    display: QuotaSourceDisplay,
  ): Promise<QuotaTestOutcome> => {
    const entry: { test?: QuotaTest<QuotaKind> } | undefined =
      quotaRegistration(display.kind);
    if (!entry?.test) return { ok: false, reason: null };
    return entry.test(
      { appId: args.appId, provider: args.provider, display },
      { t, queryClient, testAs },
    );
  };
  return args.source
    ? testAs(args.source.display)
    : { ok: false, reason: null };
}

const pickerOf = (entry: StandardQuota<QuotaKind>): PlanPicker | undefined =>
  entry.pickPlan ? (data) => entry.pickPlan?.(data) : undefined;

/**
 * 供应商卡片副标题末尾的套餐读哪个额度查询的缓存；这种额度不在副标题跟套餐时为 null。
 */
export function quotaCardPlanQuery(
  appId: AppId,
  source: ProviderQuotaSource | null,
): { queryKey: QueryKey; pick?: PlanPicker } | null {
  if (!source) return null;
  const entry = quotaRegistration(source.display.kind);
  if (!entry || !("toView" in entry) || !entry.cardPlanKey) return null;
  const queryKey = entry.cardPlanKey({ appId, display: source.display });
  return queryKey ? { queryKey, pick: pickerOf(entry) } : null;
}

/**
 * 授权中心账号行第二行的套餐：各服务的账号额度查询顺带带回，额度查到才有。
 * 返回「账号 id → 套餐名」。
 */
export function useAccountQuotaPlans(
  service: QuotaAccountService,
  accountIds: string[],
): Record<string, string> {
  const { i18n } = useTranslation();
  const entry = accountQuotaRegistration(service);
  const suffix = entry?.account.keySuffix?.(i18n.language) ?? [];
  return useQuotaPlansByKey(
    entry
      ? accountIds.map((id) => [
          id,
          [...entry.account.keyPrefix, id, ...suffix],
        ])
      : [],
    entry ? pickerOf(entry) : undefined,
  );
}
