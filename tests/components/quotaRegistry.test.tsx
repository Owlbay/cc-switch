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
import type { AppId } from "@/lib/api/types";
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
  options: { isCurrent?: boolean; autoQueryMinutes?: number | null } = {},
) {
  return withClient(
    client,
    <ProviderQuotaFooter
      appId={appId}
      provider={provider}
      source={quotaSource(display, options.autoQueryMinutes ?? null)}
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

  it("polls the current card at the resolved interval, five minutes by default", async () => {
    const interval = (client: QueryClient, key: unknown[]) => {
      const options = client.getQueryCache().find({ queryKey: key })
        ?.observers[0]?.options as { refetchInterval?: unknown } | undefined;
      return options?.refetchInterval;
    };
    const key = ["claude_official", "quota", "acc"];
    const display: QuotaDisplay = { kind: "claudeAccount", accountId: "acc" };

    const resolved = createTestQueryClient();
    renderCard(resolved, "claude", display, { autoQueryMinutes: 12 });
    await waitFor(() => expect(interval(resolved, key)).toBe(12 * 60_000));

    const fallback = createTestQueryClient();
    renderCard(fallback, "claude", display);
    await waitFor(() => expect(interval(fallback, key)).toBe(5 * 60_000));

    // 不是正在用的那张卡、或间隔为 0：只查一次，不轮询
    const idle = createTestQueryClient();
    renderCard(idle, "claude", display, { isCurrent: false });
    await waitFor(() => expect(idle.getQueryData(key)).toBeDefined());
    expect(interval(idle, key)).toBe(false);
  });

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
});
