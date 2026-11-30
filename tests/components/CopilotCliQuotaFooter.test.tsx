import { QueryClientProvider } from "@tanstack/react-query";
import {
  fireEvent,
  render as rtlRender,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import type {
  ProviderQuotaSources,
  QuotaDisplay,
} from "@/lib/api/subscription";
import { providerQuotaSourcesQueryOptions } from "@/lib/query/quotaSource";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaSource, resolvedQuotaSource } from "../utils/quotaSource";
import type { Provider } from "@/types";

type CopilotCliDisplay = Extract<QuotaDisplay, { kind: "copilotCli" }>;

const quotaCalls = vi.hoisted(
  () => [] as Array<{ accountId: string | null; minutes?: number }>,
);

vi.mock("@/lib/query/copilot", () => ({
  copilotQuotaKey: (accountId: string | null) => [
    "copilot",
    "quota",
    accountId ?? "default",
  ],
  useCopilotQuota: (
    accountId: string | null,
    options?: { autoQueryIntervalMinutes?: number },
  ) => {
    quotaCalls.push({ accountId, minutes: options?.autoQueryIntervalMinutes });
    return {
      data: {
        success: true,
        plan: "individual",
        resetDate: null,
        tiers: [{ name: "premium", utilization: 25, resetsAt: null }],
        error: null,
        queriedAt: 1,
      },
      isFetching: false,
      refetch: vi.fn(),
    };
  },
}));

const card: Provider = {
  id: "copilot-official",
  name: "Copilot",
  settingsConfig: {},
};

/** Copilot CLI 官方卡的额度区：登记表里 `copilotCli` 这一条（自定义渲染）。 */
function renderFooter(display: CopilotCliDisplay) {
  const queryClient = createTestQueryClient();
  const view = rtlRender(
    <QueryClientProvider client={queryClient}>
      <ProviderQuotaFooter
        appId="copilot"
        provider={card}
        source={quotaSource(display, 5)}
      />
    </QueryClientProvider>,
  );
  return { queryClient, ...view };
}

describe("Copilot CLI official card quota", () => {
  beforeEach(() => {
    quotaCalls.length = 0;
  });

  it("queries the account the backend resolved, at the backend's interval", () => {
    renderFooter({ kind: "copilotCli", accountId: "bound-1", cliLogin: null });
    expect(quotaCalls).toContainEqual({ accountId: "bound-1", minutes: 5 });
  });

  // 查哪个号、定不出时为什么，都是后端随额度来源给的：这里不再读卡上的绑定，也不自己去问
  // Copilot CLI 登着谁
  it("takes the account from the resolved source of the fixture cards", () => {
    const bound: Provider = {
      id: "copilot-cli-bound",
      name: "copilot-cli-bound",
      category: "official",
      settingsConfig: { env: { COPILOT_MODEL: "gpt-5" } },
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "gh-1",
        },
      },
    };
    const unbound: Provider = {
      id: "copilot-cli-unbound",
      name: "copilot-cli-unbound",
      category: "official",
      settingsConfig: { env: { COPILOT_MODEL: "gpt-5" } },
      meta: {
        usage_script: {
          enabled: true,
          language: "javascript",
          code: "",
          templateType: "custom",
        },
      },
    };
    expect(resolvedQuotaSource("copilot", bound)?.display).toEqual({
      kind: "copilotCli",
      accountId: "gh-1",
      cliLogin: null,
    });
    // CLI 登着的号在授权中心里：跟着它
    expect(
      resolvedQuotaSource("copilot", unbound, "signedIn")?.display,
    ).toEqual({ kind: "copilotCli", accountId: "gh-cli", cliLogin: null });
    // CLI 没登录：定不出账号，也没有用户名
    expect(resolvedQuotaSource("copilot", unbound)?.display).toEqual({
      kind: "copilotCli",
      accountId: null,
      cliLogin: null,
    });
  });

  it("explains when the signed-in account is not in the Auth Center", () => {
    renderFooter({ kind: "copilotCli", accountId: null, cliLogin: "octo" });
    expect(quotaCalls).toHaveLength(0);
    expect(document.body.textContent).toContain("quota.failed");
    expect(document.body.textContent).toContain(
      "copilot.quota.accountNotInAuthCenter",
    );
  });

  it("explains when Copilot CLI is not signed in", () => {
    renderFooter({ kind: "copilotCli", accountId: null, cliLogin: null });
    expect(quotaCalls).toHaveLength(0);
    expect(screen.getByText(/quota\.failed/)).toBeTruthy();
    expect(document.body.textContent).toContain("copilot.quota.notSignedIn");
  });

  // 定不出账号时 ↻ 重读的是 CLI 的登录：让后端重新解析这个应用的额度来源
  it("re-resolves the quota sources when the refresh button is pressed", async () => {
    const sources: ProviderQuotaSources = {};
    const { queryClient } = renderFooter({
      kind: "copilotCli",
      accountId: null,
      cliLogin: null,
    });
    const { queryKey } = providerQuotaSourcesQueryOptions("copilot");
    queryClient.setQueryData(queryKey, sources);
    expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(false);

    fireEvent.click(screen.getByRole("button"));
    await waitFor(() =>
      expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true),
    );
  });
});
