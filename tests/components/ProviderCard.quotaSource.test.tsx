import fs from "node:fs";
import path from "node:path";
import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { delay, http, HttpResponse } from "msw";
import { describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { ProviderQuotaSource, QuotaDisplay } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import { footerProps } from "../utils/quotaFooterMock";
import { quotaSource, seedQuotaSource } from "../utils/quotaSource";

vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/lib/query/queries", () => ({
  useUsageQuery: () => ({ data: undefined }),
}));

vi.mock("@/components/quota/ProviderQuotaFooter", async () => ({
  ProviderQuotaFooter: (await import("../utils/quotaFooterMock"))
    .ProviderQuotaFooterMock,
}));

/** 一张自己带着用量脚本配置的第三方卡：卡片不能凭这些字段自己决定画什么。 */
const scriptedRelay: Provider = {
  id: "relay",
  name: "Relay",
  category: "third_party",
  websiteUrl: "https://relay.example.test",
  settingsConfig: { env: { ANTHROPIC_BASE_URL: "https://relay.example.test" } },
  meta: {
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "",
      templateType: "balance",
      autoQueryInterval: 30,
    },
  },
};

function renderCard(
  options: {
    appId?: AppId;
    source?: ProviderQuotaSource | null;
    provider?: Provider;
  } = {},
) {
  const appId = options.appId ?? "claude";
  const provider = options.provider ?? scriptedRelay;
  const queryClient = createTestQueryClient();
  if (options.source !== undefined) {
    seedQuotaSource(queryClient, appId, provider.id, options.source);
  }
  render(
    <QueryClientProvider client={queryClient}>
      <ProviderCard
        provider={provider}
        appId={appId}
        isCurrent={true}
        presentation={{ chips: [], buttons: [] }}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
        onDuplicate={vi.fn()}
      />
    </QueryClientProvider>,
  );
}

describe("ProviderCard draws the quota source resolved by the backend", () => {
  it("shows no quota area until the source has arrived, then the resolved one", async () => {
    let release: () => void = () => {};
    const released = new Promise<void>((resolve) => {
      release = resolve;
    });
    server.use(
      http.post("http://tauri.local/get_provider_quota_sources", async () => {
        await released;
        return HttpResponse.json({
          relay: quotaSource({ kind: "copilot", accountId: null }),
        });
      }),
    );

    renderCard();
    await delay(20);
    // 卡上明明开着用量脚本，来源没到之前也不先画脚本额度
    expect(screen.queryByTestId("quota-footer")).not.toBeInTheDocument();
    expect(footerProps).not.toHaveBeenCalled();

    release();
    expect(await screen.findByTestId("quota-footer")).toHaveTextContent(
      "copilot",
    );
    expect(footerProps).not.toHaveBeenCalledWith("script", expect.anything());
  });

  it("shows no quota area when the backend says the card has none", () => {
    renderCard({ source: null });
    expect(screen.queryByTestId("quota-footer")).not.toBeInTheDocument();
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilotCli", accountId: "gh-1", cliLogin: null }, "copilot"],
    [{ kind: "copilot", accountId: "gh-1" }, "claude"],
    [{ kind: "codexAccount", accountId: null }, "claude"],
    [{ kind: "xaiAccount", accountId: "xai-1" }, "codex"],
    [{ kind: "workbuddy", accountId: "wb-1" }, "workbuddy"],
    [{ kind: "codebuddy", accountId: "u1" }, "codebuddy"],
    [{ kind: "kimi", accountId: "relay" }, "kimi"],
    [{ kind: "claudeAccount", accountId: "work:org" }, "claude"],
    [{ kind: "agyAccount", accountId: "sub-b" }, "agy"],
    [{ kind: "clientLogin" }, "gemini"],
    [{ kind: "script", multiPlan: true }, "claude"],
  ])("hands %j to the quota registry as resolved", (display, appId) => {
    renderCard({ appId, source: quotaSource(display) });

    expect(screen.getByTestId("quota-footer")).toHaveTextContent(display.kind);
    expect(footerProps).toHaveBeenCalledWith(
      display.kind,
      expect.objectContaining({
        appId,
        provider: scriptedRelay,
        source: quotaSource(display),
        isCurrent: true,
      }),
    );
  });

  it("passes on the resolved polling interval untouched", () => {
    renderCard({
      source: quotaSource({ kind: "claudeAccount", accountId: "a" }, 12),
    });
    expect(footerProps).toHaveBeenLastCalledWith(
      "claudeAccount",
      expect.objectContaining({
        source: expect.objectContaining({ autoQueryMinutes: 12 }),
      }),
    );

    renderCard({
      source: quotaSource({ kind: "codexAccount", accountId: null }, 5),
    });
    expect(footerProps).toHaveBeenLastCalledWith(
      "codexAccount",
      expect.objectContaining({
        source: expect.objectContaining({ autoQueryMinutes: 5 }),
      }),
    );
  });
});

// 额度属于谁只在后端解析（`services/quota/source.rs`）。卡片再去读用量开关、模板名，
// 或者自己拼额度查询键，就又是一份会和后端、托盘走岔的来源判断。
describe("ProviderCard does not decide the quota source itself", () => {
  const source = fs.readFileSync(
    path.resolve(__dirname, "../../src/components/providers/ProviderCard.tsx"),
    "utf8",
  );

  it.each([
    ["the usage toggle / template / interval", /usage_script/],
    ["usage template names", /templateType|TEMPLATE_TYPES/],
    ["the client-login quota query key", /subscriptionKeys/],
    ["hand-built quota query keys", /["'`]quota["'`]/],
    [
      "a quota component per service",
      /from "@\/components\/(providers\/)?\w+QuotaFooter"|switch \(quotaDisplay\.kind\)/,
    ],
    [
      "its own enabled flags",
      /\b(const|let)\s+\w*(usageEnabled|QuotaEnabled)\b/,
    ],
    [
      "the official-subscription switch",
      /officialSubscriptionEnabled|isOfficialSubscriptionUsage/,
    ],
  ])("never reads %s", (_, pattern) => {
    expect(source).not.toMatch(pattern);
  });

  it("asks the backend-resolved source instead", () => {
    expect(source).toContain("useProviderQuotaSource(appId, provider.id)");
  });
});
