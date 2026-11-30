import type { ReactNode } from "react";
import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import { subscriptionKeys } from "@/lib/query/subscription";
import { usageKeys } from "@/lib/query/usage";
import { managedAuthStatusQueryKey } from "@/lib/query/managedAuth";
import { copilotQuotaFromUsage, copilotQuotaKey } from "@/lib/query/copilot";
import type { CopilotUsageResponse } from "@/lib/api/copilot";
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

/** 一份 GitHub 用量回包：Credits 总额 `entitlement`、剩 `remaining`，补全和聊天不限量。 */
const copilotUsage = (
  entitlement: number,
  remaining: number,
): CopilotUsageResponse => {
  const unlimited = {
    entitlement: 0,
    remaining: 0,
    percent_remaining: 100,
    unlimited: true,
  };
  return {
    copilot_plan: "individual",
    access_type_sku: "monthly_subscriber_quota",
    quota_reset_date: "2026-12-01",
    quota_snapshots: {
      chat: unlimited,
      completions: unlimited,
      premium_interactions: {
        entitlement,
        remaining,
        percent_remaining: 0,
        unlimited: false,
      },
    },
  };
};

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
    expect(
      client.getQueryData(subscriptionKeys.quota("codex")),
    ).toBeUndefined();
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

    // 脚本查询命令替按账号存的卡查完，单独通知按卡片缓存的那份（不带仓库键）
    emit({
      kind: "script",
      appType: "codex",
      providerId: "copilot-card",
      data,
    });
    expect(
      client.getQueryData(usageKeys.script("copilot-card", "codex")),
    ).toEqual(data);
  });

  // Copilot 账号键下是 GitHub 的原始用量：桥把它转成 useCopilotQuota 的那种结果，写进
  // 卡片和授权中心账号行共用的那条查询缓存。托盘查到的卡片立刻看得到
  it("syncs a Copilot account's raw usage to the query useCopilotQuota reads", () => {
    const client = mountBridge();
    const account = { kind: "account", service: "copilot", accountId: "gh-1" };
    emit({
      kind: "copilot",
      key: account,
      appType: "claude",
      providerId: "copilot-card",
      data: { usage: copilotUsage(300, 180), error: null, queriedAt: 42 },
    });
    const expected = copilotQuotaFromUsage(copilotUsage(300, 180), 42);
    expect(client.getQueryData(copilotQuotaKey("gh-1"))).toEqual(expected);
    expect(expected.tiers).toEqual([
      expect.objectContaining({
        name: "premium",
        utilization: 40,
        remaining: 180,
        entitlement: 300,
      }),
    ]);
    // 不是默认账号：跟着默认账号走的卡用的那条不动；也不写按卡片缓存的脚本结果
    expect(client.getQueryData(copilotQuotaKey(null))).toBeUndefined();
    expect(
      client.getQueryData(usageKeys.script("copilot-card", "claude")),
    ).toBeUndefined();
  });

  it("also updates the default Copilot query when the account is the default one", () => {
    const client = mountBridge();
    client.setQueryData(managedAuthStatusQueryKey("github_copilot"), {
      default_account_id: "gh-1",
      accounts: [],
    });
    emit({
      kind: "copilot",
      key: { kind: "account", service: "copilot", accountId: "gh-1" },
      data: { usage: copilotUsage(300, 30), error: null, queriedAt: 7 },
    });
    const expected = copilotQuotaFromUsage(copilotUsage(300, 30), 7);
    expect(client.getQueryData(copilotQuotaKey("gh-1"))).toEqual(expected);
    expect(client.getQueryData(copilotQuotaKey(null))).toEqual(expected);
  });

  // 没查到的通知不写：查询命令对没查到一律报错、界面留着上一次查到的，托盘那边查失败时
  // 卡片也一样留着
  it("keeps the cached Copilot quota when the notification carries a failure", () => {
    const client = mountBridge();
    const cached = copilotQuotaFromUsage(copilotUsage(300, 180), 1);
    client.setQueryData(copilotQuotaKey("gh-1"), cached);
    emit({
      kind: "copilot",
      key: { kind: "account", service: "copilot", accountId: "gh-1" },
      data: {
        usage: null,
        failureKind: "loginExpired",
        error: "token rejected",
        queriedAt: null,
      },
    });
    expect(client.getQueryData(copilotQuotaKey("gh-1"))).toEqual(cached);
  });

  it("ignores results it has no query for", () => {
    const client = mountBridge();
    emit({
      kind: "script",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      appType: null,
      providerId: null,
      data: { success: true },
    });
    // 按供应商存的键下不会有 Copilot 的原始用量
    emit({
      kind: "copilot",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      data: { usage: copilotUsage(300, 180), error: null, queriedAt: 1 },
    });
    emit({
      kind: "codebuddy",
      key: { kind: "account", service: "codebuddy", accountId: "cb-1" },
      data: {},
    });
    expect(client.getQueryCache().getAll()).toHaveLength(0);
  });
});
