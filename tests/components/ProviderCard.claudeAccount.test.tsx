import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { Provider } from "@/types";
import type { ProviderQuotaSource } from "@/lib/api/subscription";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaSource, seedQuotaSource } from "../utils/quotaSource";

const claudeQuotaProps = vi.hoisted(() => vi.fn());
const getClaudeDefaultPlan = vi.hoisted(() => vi.fn());
const claudeLineProps = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/subscription", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/lib/api/subscription")>();
  return {
    subscriptionApi: { ...actual.subscriptionApi, getClaudeDefaultPlan },
  };
});

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/components/quota/ProviderQuotaFooter", async () => ({
  ProviderQuotaFooter: (
    await import("../utils/quotaFooterMock")
  ).quotaFooterByKind({
    clientLogin: () => <div>default-login-quota</div>,
    claudeAccount: (call) => {
      claudeQuotaProps(call);
      return <div>claude-account-quota</div>;
    },
  }),
}));
vi.mock("@/components/providers/forms/ClaudeOfficialSection", () => ({
  ClaudeBoundAccountLine: (props: { showPlan?: boolean }) => {
    claudeLineProps(props);
    return <div>account-line</div>;
  },
}));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/lib/query/queries", () => ({
  useUsageQuery: () => ({ data: undefined }),
}));

const boundCard = (meta: Provider["meta"] = {}): Provider => ({
  id: "claude-work",
  name: "Claude Work",
  category: "official",
  settingsConfig: { env: {} },
  meta: {
    authBinding: {
      source: "managed_account",
      authProvider: "claude_official",
      accountId: "work:org",
    },
    ...meta,
  },
});

const officialUsage = (enabled: boolean): Provider["meta"] => ({
  usage_script: {
    enabled,
    language: "javascript",
    code: "",
    templateType: "official_subscription",
  },
});

// 后端对这几种卡解析出的额度来源
const boundAccountQuota = quotaSource(
  { kind: "claudeAccount", accountId: "work:org" },
  5,
);
const defaultLoginQuota = quotaSource({ kind: "clientLogin" }, 0);

function renderCard(
  provider: Provider,
  source: ProviderQuotaSource | null,
  isCurrent = false,
) {
  const queryClient = createTestQueryClient();
  seedQuotaSource(queryClient, "claude", provider.id, source);
  return render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId="claude"
        isCurrent={isCurrent}
        presentation={{ chips: [], buttons: [] }}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
      />
    </QueryClientProvider>,
  );
}

describe("ProviderCard with a Claude official account", () => {
  it("shows the bound account's quota by default, even when not current", () => {
    claudeQuotaProps.mockClear();
    renderCard(boundCard(), boundAccountQuota);
    expect(screen.getByText("account-line")).toBeInTheDocument();
    expect(screen.getByText("claude-account-quota")).toBeInTheDocument();
    expect(screen.queryByText("default-login-quota")).not.toBeInTheDocument();
    expect(claudeQuotaProps).toHaveBeenCalledWith(
      expect.objectContaining({ accountId: "work:org", isCurrent: false }),
    );
  });

  it("hides the quota when the user turned usage off", () => {
    renderCard(
      boundCard({
        usage_script: {
          enabled: false,
          language: "javascript",
          code: "",
          templateType: "official_subscription",
        },
      }),
      null,
      true,
    );
    expect(screen.queryByText("claude-account-quota")).not.toBeInTheDocument();
  });

  it("shows the default login's plan on a card without an account", async () => {
    getClaudeDefaultPlan.mockReset().mockResolvedValue({
      subscriptionType: "max",
      rateLimitTier: "default_claude_max_20x",
    });
    renderCard(
      {
        id: "claude-official",
        name: "Claude Official",
        category: "official",
        websiteUrl: "https://www.anthropic.com/claude-code",
        settingsConfig: { env: {} },
        meta: officialUsage(true),
      },
      defaultLoginQuota,
    );
    expect(await screen.findByText("· Max 20x")).toBeInTheDocument();
    expect(
      screen.getByText("https://www.anthropic.com/claude-code"),
    ).toBeInTheDocument();
  });

  it("doesn't read the default login's plan when usage is off or an account is bound", () => {
    getClaudeDefaultPlan.mockReset();
    renderCard(boundCard(), boundAccountQuota);
    renderCard(
      {
        id: "claude-official",
        name: "Claude Official",
        category: "official",
        websiteUrl: "https://www.anthropic.com/claude-code",
        settingsConfig: { env: {} },
        meta: officialUsage(false),
      },
      null,
    );
    expect(getClaudeDefaultPlan).not.toHaveBeenCalled();
  });

  it("only shows the bound account's plan when usage is on", () => {
    claudeLineProps.mockClear();
    renderCard(boundCard(), boundAccountQuota);
    renderCard(boundCard(officialUsage(false)), null);
    expect(claudeLineProps.mock.calls.map(([props]) => props.showPlan)).toEqual(
      [true, false],
    );
  });
});
