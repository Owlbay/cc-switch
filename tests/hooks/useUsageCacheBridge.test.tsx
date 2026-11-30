import type { ReactNode } from "react";
import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import { subscriptionKeys } from "@/lib/query/subscription";
import { usageKeys } from "@/lib/query/usage";
import { managedAuthStatusQueryKey } from "@/lib/query/managedAuth";
import type { SubscriptionQuota } from "@/types/subscription";
import { createTestQueryClient } from "../utils/testQueryClient";

const events = vi.hoisted(() => ({
  handler: undefined as ((payload: unknown) => void) | undefined,
}));
vi.mock("@/hooks/useTauriEvent", () => ({
  useTauriEvent: (_name: string, handler: (payload: unknown) => void) => {
    events.handler = handler;
  },
}));

const quota = (
  overrides: Partial<SubscriptionQuota> = {},
): SubscriptionQuota => ({
  tool: "codex_oauth",
  credentialStatus: "valid",
  credentialMessage: null,
  success: true,
  tiers: [{ name: "five_hour", utilization: 40, resetsAt: null }],
  extraUsage: null,
  error: null,
  queriedAt: 1,
  ...overrides,
});

function mountBridge(): QueryClient {
  const client = createTestQueryClient();
  renderHook(() => useUsageCacheBridge(), {
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });
  return client;
}

const emit = (payload: unknown) => events.handler?.(payload);

// 托盘触发的刷新不经前端：后端按来源键通知，桥把结果写进界面对应的查询缓存。
describe("useUsageCacheBridge", () => {
  beforeEach(() => {
    events.handler = undefined;
  });

  it("syncs a client-login quota to the app's subscription query", () => {
    const client = mountBridge();
    const data = quota({ tool: "claude" });
    emit({
      kind: "subscription",
      key: { kind: "clientLogin", app: "claude" },
      data,
    });
    expect(client.getQueryData(subscriptionKeys.quota("claude"))).toEqual(data);

    // 旧形状的通知只带应用
    const legacy = quota({ tool: "codex", queriedAt: 2 });
    emit({ kind: "subscription", appType: "codex", data: legacy });
    expect(client.getQueryData(subscriptionKeys.quota("codex"))).toEqual(
      legacy,
    );
  });

  it.each([
    ["codex", "codex_oauth"],
    ["xai", "xai_oauth"],
    ["agy", "agy_oauth"],
    ["kimi", "kimi_oauth"],
  ])("syncs a %s account quota to its account query", (service, prefix) => {
    const client = mountBridge();
    const data = quota();
    emit({
      kind: "subscription",
      key: { kind: "account", service, accountId: "acct-1" },
      data,
    });
    expect(client.getQueryData([prefix, "quota", "acct-1"])).toEqual(data);
    expect(client.getQueryData([prefix, "quota", "default"])).toBeUndefined();
  });

  it("also updates the default-account query when the account is the default one", () => {
    const client = mountBridge();
    client.setQueryData(managedAuthStatusQueryKey("codex_oauth"), {
      default_account_id: "acct-1",
      accounts: [],
    });
    const data = quota();
    emit({
      kind: "subscription",
      key: { kind: "account", service: "codex", accountId: "acct-1" },
      data,
    });
    expect(client.getQueryData(["codex_oauth", "quota", "default"])).toEqual(
      data,
    );
    emit({
      kind: "subscription",
      key: { kind: "account", service: "codex", accountId: "acct-2" },
      data: quota({ queriedAt: 9 }),
    });
    expect(client.getQueryData(["codex_oauth", "quota", "default"])).toEqual(
      data,
    );
  });

  it("keeps the plan a Claude account query already has", () => {
    const client = mountBridge();
    const key = ["claude_official", "quota", "acct-1"];
    const plan = { subscriptionType: "max", rateLimitTier: null };
    client.setQueryData(key, { ...quota({ tool: "claude" }), plan });
    const fresh = quota({ tool: "claude", queriedAt: 5 });
    emit({
      kind: "subscription",
      key: { kind: "account", service: "claude", accountId: "acct-1" },
      data: fresh,
    });
    expect(client.getQueryData(key)).toEqual({ ...fresh, plan });
  });

  it("keeps the cached plan name when the tray's result has none", () => {
    const client = mountBridge();
    const key = ["xai_oauth", "quota", "acct-1"];
    client.setQueryData(key, quota({ planName: "SuperGrok" }));
    const account = { kind: "account", service: "xai", accountId: "acct-1" };

    emit({ kind: "subscription", key: account, data: quota({ queriedAt: 2 }) });
    expect(client.getQueryData<SubscriptionQuota>(key)).toMatchObject({
      queriedAt: 2,
      planName: "SuperGrok",
    });

    // 没查到的结果不带着旧套餐名
    const failed = quota({ success: false, tiers: [], error: "expired" });
    emit({ kind: "subscription", key: account, data: failed });
    expect(client.getQueryData(key)).toEqual(failed);
  });

  it("syncs a script result to the card it was queried for", () => {
    const client = mountBridge();
    const data = { success: true, data: [{ remaining: 5, unit: "USD" }] };
    emit({
      kind: "script",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      appType: "claude",
      providerId: "relay",
      data,
    });
    expect(client.getQueryData(usageKeys.script("relay", "claude"))).toEqual(
      data,
    );

    // Copilot 账号的额度按账号存，界面按卡片缓存：通知里带着是替哪张卡查的
    emit({
      kind: "script",
      key: { kind: "account", service: "copilot", accountId: "gh-1" },
      appType: "codex",
      providerId: "copilot-card",
      data,
    });
    expect(
      client.getQueryData(usageKeys.script("copilot-card", "codex")),
    ).toEqual(data);
  });

  it("ignores results it has no query for", () => {
    const client = mountBridge();
    emit({
      kind: "script",
      key: { kind: "account", service: "copilot", accountId: "gh-1" },
      appType: null,
      providerId: null,
      data: { success: true },
    });
    emit({
      kind: "codebuddy",
      key: { kind: "account", service: "codebuddy", accountId: "cb-1" },
      data: {},
    });
    expect(client.getQueryCache().getAll()).toHaveLength(0);
  });
});
