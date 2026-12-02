import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import { delay, http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import {
  accountQuotaRegistration,
  isAccountQuotaQueryKey,
  isRefreshableAccountQuota,
  QUOTA_REGISTRY,
  quotaCardPlanQuery,
  quotaRegistration,
  useAccountQuotaPlans,
} from "@/components/quota/quotaRegistry";
import { AccountQuota } from "@/components/settings/auth/AccountQuota";
import type { QuotaAccountService, QuotaDisplay } from "@/lib/api/subscription";
import { invalidateManagedAuthQuotaCaches } from "@/lib/query/subscription";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthProvider } from "@/lib/api/auth";
import backend from "../config/backendConstants.json";
import { server } from "../msw/server";
import { quotaSource } from "../utils/quotaSource";
import { createTestQueryClient } from "../utils/testQueryClient";

const TAURI = "http://tauri.local";

const subscriptionQuota = {
  tool: "test",
  credentialStatus: "valid",
  credentialMessage: null,
  success: true,
  tiers: [{ name: "five_hour", utilization: 10, resetsAt: null }],
  extraUsage: null,
  error: null,
  queriedAt: 1,
  planName: "Pro",
};

const copilotUsage = {
  copilot_plan: "individual_pro",
  access_type_sku: "plus_monthly_subscriber_quota",
  quota_reset_date: "2026-12-01",
  quota_snapshots: {
    premium_interactions: {
      entitlement: 100,
      remaining: 60,
      percent_remaining: 60,
      unlimited: false,
    },
    completions: {
      entitlement: 0,
      remaining: 0,
      percent_remaining: 100,
      unlimited: true,
    },
    chat: {
      entitlement: 0,
      remaining: 0,
      percent_remaining: 100,
      unlimited: true,
    },
  },
};

const codebuddyQuota = {
  credentialStatus: "valid",
  success: true,
  planName: "Pro",
  isPaid: true,
  enterprise: false,
  unlimited: false,
  total: 100,
  remaining: 40,
  used: 60,
  expiries: null,
  error: null,
  queriedAt: 1,
};

const workbuddyQuota = {
  snapshot: {
    planName: "体验版",
    total: 100,
    remaining: 40,
    used: 60,
    unlimited: false,
    expiries: null,
    queriedAt: 1,
  },
  current: true,
  unavailable: null,
  error: null,
};

/** 各额度命令都有结果可回：这里只看登记表把查询、转行、缓存键接对了没有。 */
beforeEach(() => {
  const reply = (command: string, payload: unknown) =>
    http.post(`${TAURI}/${command}`, () => HttpResponse.json(payload as never));
  server.use(
    reply("get_subscription_quota", subscriptionQuota),
    reply("get_codex_oauth_quota", subscriptionQuota),
    reply("get_xai_oauth_quota", subscriptionQuota),
    reply("get_claude_account_quota", subscriptionQuota),
    reply("agy_account_quota", subscriptionQuota),
    reply("kimi_oauth_quota", subscriptionQuota),
    reply("kimi_oauth_status", {
      accounts: [],
      currentAccountId: null,
      primaryHidden: false,
    }),
    reply("copilot_get_usage", copilotUsage),
    reply("copilot_get_usage_for_account", copilotUsage),
    reply("codebuddy_account_quota", codebuddyQuota),
    reply("workbuddy_account_quota", workbuddyQuota),
  );
});

const withClient = (client: QueryClient, ui: React.ReactElement) =>
  render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);

const provider = { id: "card", name: "Card", settingsConfig: {} };

function renderCard(
  client: QueryClient,
  appId: AppId,
  display: QuotaDisplay,
  options: { isCurrent?: boolean; autoQueryMinutes?: number } = {},
) {
  return withClient(
    client,
    <ProviderQuotaFooter
      appId={appId}
      provider={provider}
      source={quotaSource(display, options.autoQueryMinutes)}
      isCurrent={options.isCurrent ?? true}
    />,
  );
}

describe("quota registry", () => {
  // 种类和账号服务的清单取自后端生成的夹具（frontend_parity_tests.rs）：后端加了一种、
  // 前端没登记，这里就会失败
  it("has an entry for every display kind the backend sends", () => {
    expect(Object.keys(QUOTA_REGISTRY).sort()).toEqual(
      [...backend.quotaEnums.displayKinds].sort(),
    );
    for (const kind of backend.quotaEnums.displayKinds) {
      expect(quotaRegistration(kind), kind).toBeDefined();
    }
  });

  it("has an account entry for every account service the backend sends", () => {
    for (const service of backend.quotaEnums.accountServices) {
      expect(accountQuotaRegistration(service)?.account, service).toBeDefined();
    }
  });

  it("shows nothing for a display kind it does not know, and warns once", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const unknown = { kind: "futureKind" } as unknown as QuotaDisplay;
      expect(quotaRegistration("futureKind")).toBeUndefined();
      // 原型上的名字不是登记的种类
      expect(quotaRegistration("toString")).toBeUndefined();
      expect(quotaCardPlanQuery("claude", quotaSource(unknown))).toBeNull();

      const client = createTestQueryClient();
      const { container, rerender } = withClient(
        client,
        <div data-testid="card">
          <span>card body</span>
          <ProviderQuotaFooter
            appId="claude"
            provider={provider}
            source={quotaSource(unknown)}
          />
        </div>,
      );
      rerender(
        <QueryClientProvider client={client}>
          <div data-testid="card">
            <span>card body</span>
            <ProviderQuotaFooter
              appId="claude"
              provider={provider}
              source={quotaSource(unknown)}
            />
          </div>
        </QueryClientProvider>,
      );
      // 卡片其余部分照常，额度区什么都不画
      expect(screen.getByText("card body")).toBeInTheDocument();
      expect(
        container.querySelector('[data-testid="card"]')?.children,
      ).toHaveLength(1);
      const aboutKind = warn.mock.calls.filter((call) =>
        String(call[0]).includes('"futureKind"'),
      );
      expect(aboutKind).toHaveLength(1);
    } finally {
      warn.mockRestore();
    }
  });

  it("shows nothing for an account service it does not know, and warns once", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const unknown = "futureService" as QuotaAccountService;
      expect(accountQuotaRegistration(unknown)).toBeUndefined();
      function Row() {
        const plans = useAccountQuotaPlans(unknown, ["acc"]);
        return (
          <div data-testid="row">
            <span>row body {Object.keys(plans).length}</span>
            <AccountQuota service={unknown} accountId="acc" login="me" />
          </div>
        );
      }
      const { container } = withClient(createTestQueryClient(), <Row />);
      expect(screen.getByText("row body 0")).toBeInTheDocument();
      expect(
        container.querySelector('[data-testid="row"]')?.children,
      ).toHaveLength(1);
      const aboutService = warn.mock.calls.filter((call) =>
        String(call[0]).includes('"futureService"'),
      );
      expect(aboutService).toHaveLength(1);
    } finally {
      warn.mockRestore();
    }
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "codexAccount", accountId: "acc" }, "claude"],
    [{ kind: "xaiAccount", accountId: null }, "codex"],
    [{ kind: "claudeAccount", accountId: "acc" }, "claude"],
    [{ kind: "agyAccount", accountId: "acc" }, "agy"],
    [{ kind: "kimi", accountId: "acc" }, "kimi"],
    [{ kind: "clientLogin" }, "grokbuild"],
    [{ kind: "copilot", accountId: "acc" }, "claude"],
  ])("draws %j on a card through the shared footer", async (display, appId) => {
    renderCard(createTestQueryClient(), appId, display);
    // 一档写成一行「剩余 x%」，整列能点着刷新
    expect(await screen.findByText("quota.tierLeft")).toBeInTheDocument();
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
  });

  it("draws CodeBuddy credits as plan name and remaining on one line", async () => {
    const client = createTestQueryClient();
    client.setQueryData(["managed-auth-status", "codebuddy_oauth"], {
      provider: "codebuddy_oauth",
      authenticated: true,
      default_account_id: "acc",
      accounts: [{ id: "acc", login: "alice", requires_reauth: false }],
    });
    renderCard(client, "codebuddy", { kind: "codebuddy", accountId: "acc" });
    expect(await screen.findByText("Pro 40")).toBeInTheDocument();
  });

  it("shows nothing for a client-login card that is not the current one", async () => {
    const client = createTestQueryClient();
    client.setQueryData(["subscription", "quota", "codex"], subscriptionQuota);
    const { container } = renderCard(
      client,
      "codex",
      { kind: "clientLogin" },
      { isCurrent: false },
    );
    await delay(20);
    expect(container).toBeEmptyDOMElement();
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilot", accountId: "acc" }, "claude"],
    [{ kind: "copilot", accountId: null }, "claude"],
    [{ kind: "codexAccount", accountId: null }, "claude"],
    [{ kind: "xaiAccount", accountId: "acc" }, "codex"],
    [{ kind: "kimi", accountId: "acc" }, "kimi"],
    [{ kind: "agyAccount", accountId: "acc" }, "agy"],
    [{ kind: "clientLogin" }, "grokbuild"],
  ])(
    "reads the card plan for %j from the cache entry its query fills",
    async (display, appId) => {
      const client = createTestQueryClient();
      const plan = quotaCardPlanQuery(appId, quotaSource(display));
      expect(plan).not.toBeNull();
      renderCard(client, appId, display);
      await waitFor(() =>
        expect(client.getQueryData(plan!.queryKey)).toBeDefined(),
      );
    },
  );

  it.each(backend.quotaEnums.accountServices as QuotaAccountService[])(
    "queries a %s account row under the key the registry declares",
    async (service) => {
      const client = createTestQueryClient();
      const { keyPrefix, keySuffix } =
        accountQuotaRegistration(service)!.account;
      const key = [...keyPrefix, "acc", ...(keySuffix?.("zh") ?? [])];
      withClient(
        client,
        <AccountQuota service={service} accountId="acc" login="me" />,
      );
      await waitFor(() => expect(client.getQueryData(key)).toBeDefined());
      // 查到之后画成额度条，旁边有这个号自己的刷新按钮
      expect(await screen.findAllByRole("meter")).not.toHaveLength(0);
      expect(
        screen.getByRole("button", { name: "刷新 me 的额度" }),
      ).toBeInTheDocument();
      expect(isAccountQuotaQueryKey(key)).toBe(true);
      expect(isRefreshableAccountQuota(key, client)).toBe(true);
    },
  );

  it("says the account quota is loading until the first result arrives", async () => {
    let release: () => void = () => {};
    const released = new Promise<void>((resolve) => {
      release = resolve;
    });
    server.use(
      http.post(`${TAURI}/get_codex_oauth_quota`, async () => {
        await released;
        return HttpResponse.json(subscriptionQuota);
      }),
    );
    withClient(
      createTestQueryClient(),
      <AccountQuota service="codex" accountId="acc" login="me" />,
    );
    expect(await screen.findByText("正在查询额度…")).toBeInTheDocument();
    release();
    expect(await screen.findAllByRole("meter")).toHaveLength(1);
    expect(screen.queryByText("正在查询额度…")).not.toBeInTheDocument();
  });

  const pollInterval = (client: QueryClient, key: readonly unknown[]) => {
    const options = client.getQueryCache().find({ queryKey: key })?.observers[0]
      ?.options as { refetchInterval?: unknown } | undefined;
    return options?.refetchInterval;
  };

  // 定时重查的间隔只有一个来源：后端随额度来源下发的 autoQueryMinutes。各种卡的查询都照它
  // 轮询，登记表和 hook 里没有自己的默认值
  it.each<[QuotaDisplay, AppId, unknown[]]>([
    [
      { kind: "copilot", accountId: "acc" },
      "claude",
      ["copilot", "quota", "acc"],
    ],
    [
      { kind: "copilotCli", accountId: "acc", cliLogin: null },
      "copilot",
      ["copilot", "quota", "acc"],
    ],
    [
      { kind: "codexAccount", accountId: "acc" },
      "claude",
      ["codex_oauth", "quota", "acc"],
    ],
    [
      { kind: "xaiAccount", accountId: null },
      "codex",
      ["xai_oauth", "quota", "default"],
    ],
    [
      { kind: "claudeAccount", accountId: "acc" },
      "claude",
      ["claude_official", "quota", "acc"],
    ],
    [
      { kind: "agyAccount", accountId: "acc" },
      "agy",
      ["agy_oauth", "quota", "acc"],
    ],
    [
      { kind: "kimi", accountId: "acc" },
      "kimi",
      ["kimi_oauth", "quota", "acc"],
    ],
    [
      { kind: "clientLogin" },
      "grokbuild",
      ["subscription", "quota", "grokbuild"],
    ],
    [
      { kind: "workbuddy", accountId: "acc" },
      "workbuddy",
      ["workbuddy-account-quota", "acc"],
    ],
  ])(
    "polls the current %j card at the interval the backend resolved",
    async (display, appId, key) => {
      const resolved = createTestQueryClient();
      renderCard(resolved, appId, display, { autoQueryMinutes: 7 });
      await waitFor(() => expect(pollInterval(resolved, key)).toBe(7 * 60_000));

      // 间隔为 0：只查一次，不轮询
      const off = createTestQueryClient();
      renderCard(off, appId, display, { autoQueryMinutes: 0 });
      await waitFor(() => expect(off.getQueryData(key)).toBeDefined());
      expect(pollInterval(off, key)).toBe(false);
    },
  );

  it("does not poll a card that is not the current one", async () => {
    const key = ["claude_official", "quota", "acc"];
    const idle = createTestQueryClient();
    renderCard(
      idle,
      "claude",
      { kind: "claudeAccount", accountId: "acc" },
      { isCurrent: false, autoQueryMinutes: 12 },
    );
    await waitFor(() => expect(idle.getQueryData(key)).toBeDefined());
    expect(pollInterval(idle, key)).toBe(false);
  });

  // 授权中心的账号行不轮询：打开页面时查一次
  it.each(backend.quotaEnums.accountServices as QuotaAccountService[])(
    "does not poll a %s account row",
    async (service) => {
      const client = createTestQueryClient();
      const { keyPrefix, keySuffix } =
        accountQuotaRegistration(service)!.account;
      const key = [...keyPrefix, "acc", ...(keySuffix?.("zh") ?? [])];
      withClient(
        client,
        <AccountQuota service={service} accountId="acc" login="me" />,
      );
      await waitFor(() => expect(client.getQueryData(key)).toBeDefined());
      expect(pollInterval(client, key) || false).toBe(false);
    },
  );

  it("only treats registered account quota queries as refreshable", () => {
    const client = createTestQueryClient();
    for (const key of [
      ["agy_oauth", "last_quota", "acc"],
      ["claude_official", "default_plan"],
      ["subscription", "quota", "claude"],
      ["providers", "claude"],
    ]) {
      expect(isAccountQuotaQueryKey(key), key.join("/")).toBe(false);
      expect(isRefreshableAccountQuota(key, client)).toBe(false);
    }
    // 还没定下账号的查询（卡上绑的号不在了）不拿去重查
    expect(
      isRefreshableAccountQuota(
        ["codebuddy_oauth", "quota", null, "zh"],
        client,
      ),
    ).toBe(false);
    expect(
      isRefreshableAccountQuota(["workbuddy-account-quota", null], client),
    ).toBe(false);
  });

  // 授权中心移除账号、登出、换默认账号后清的额度缓存（`invalidateManagedAuthQuotaCaches`）
  // 里写着各服务的键前缀，和登记表里的 `keyPrefix` 是两份。这张表把两边对上：每个账号服务
  // 都要在这里表态（后端加了账号服务而这里没写，typecheck 和下面第一条都过不了），写了
  // 授权中心服务名的，它登记的键必须真的被那个函数清掉。
  const AUTH_PROVIDER_OF = {
    codex: "codex_oauth",
    claude: "claude_official",
    xai: "xai_oauth",
    agy: "agy_oauth",
    copilot: "github_copilot",
    codebuddy: "codebuddy_oauth",
    // 那个函数不管这两家（和上游一致）：Kimi 的账号有自己的删除命令，不经授权中心的
    // 通用移除 / 登出；`workbuddy_account` 不在它的分支里
    kimi: null,
    workbuddy: null,
  } as const satisfies Record<QuotaAccountService, ManagedAuthProvider | null>;

  it("says for every account service whether auth-center changes clear its quota cache", () => {
    expect(Object.keys(AUTH_PROVIDER_OF).sort()).toEqual(
      [...backend.quotaEnums.accountServices].sort(),
    );
    // 跟默认账号走的服务一定归授权中心管，而且就是登记表里写的那个服务名
    for (const service of backend.quotaEnums
      .accountServices as QuotaAccountService[]) {
      const { defaultAccountOf } = accountQuotaRegistration(service)!.account;
      if (defaultAccountOf) {
        expect(AUTH_PROVIDER_OF[service], service).toBe(defaultAccountOf);
      }
    }
  });

  it.each(
    (
      Object.entries(AUTH_PROVIDER_OF) as [
        QuotaAccountService,
        ManagedAuthProvider | null,
      ][]
    ).filter(
      (entry): entry is [QuotaAccountService, ManagedAuthProvider] =>
        entry[1] !== null,
    ),
  )(
    "clears %s account quota caches under the registered key",
    async (service, authProvider) => {
      const account = accountQuotaRegistration(service)!.account;
      const keyOf = (accountId: string) => [
        ...account.keyPrefix,
        accountId,
        ...(account.keySuffix?.("zh") ?? []),
      ];
      for (const options of [{ accountId: "acc" }, { allAccounts: true }]) {
        const client = createTestQueryClient();
        client.setQueryData(keyOf("acc"), subscriptionQuota);
        await invalidateManagedAuthQuotaCaches(client, authProvider, options);
        expect(
          client.getQueryData(keyOf("acc")),
          JSON.stringify(options),
        ).toBeUndefined();
        client.clear();
      }
      // 只清指定的号，别的号留着
      const client = createTestQueryClient();
      client.setQueryData(keyOf("acc"), subscriptionQuota);
      client.setQueryData(keyOf("other"), subscriptionQuota);
      await invalidateManagedAuthQuotaCaches(client, authProvider, {
        accountId: "acc",
      });
      expect(client.getQueryData(keyOf("other"))).toBeDefined();
      // 没绑账号的卡用 "default" 当账号 id：换默认账号（不带参数）也要清掉那一条
      if (account.defaultAccountOf) {
        client.setQueryData(keyOf("default"), subscriptionQuota);
        await invalidateManagedAuthQuotaCaches(client, authProvider);
        expect(client.getQueryData(keyOf("default"))).toBeUndefined();
      }
      client.clear();
    },
  );
});
