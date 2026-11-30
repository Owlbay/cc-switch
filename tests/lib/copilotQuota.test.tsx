import type { ReactNode } from "react";
import type { TFunction } from "i18next";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { createTestQueryClient } from "../utils/testQueryClient";

const copilotGetUsageForAccount = vi.hoisted(() => vi.fn());
const copilotGetUsage = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/copilot", () => ({
  copilotGetUsage,
  copilotGetUsageForAccount,
}));

import {
  copilotPlanLabel,
  copilotQuotaFromUsage,
  copilotQuotaKey,
  useCopilotQuota,
  type CopilotQuotaTier,
} from "@/lib/query/copilot";
import { copilotQuotaRows } from "@/components/quota/copilotQuotaLines";

const detail = (
  entitlement: number,
  remaining: number,
  unlimited = false,
  has_quota = true,
) => ({
  entitlement,
  remaining,
  percent_remaining: entitlement ? (remaining / entitlement) * 100 : 100,
  unlimited,
  has_quota,
});

function wrapper({ children }: { children: ReactNode }) {
  const client = createTestQueryClient();
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const t = ((key: string, params?: Record<string, unknown>) =>
  params ? `${key} ${JSON.stringify(params)}` : key) as unknown as TFunction;

describe("useCopilotQuota", () => {
  it("marks Free's Credits as not included and keeps its capped quotas", async () => {
    // 真实 Free 号的响应：Credits 总额 0、has_quota=false；补全 2000、聊天 200
    copilotGetUsageForAccount.mockResolvedValue({
      copilot_plan: "individual",
      access_type_sku: "free_limited_copilot",
      quota_reset_date: "2026-12-01",
      quota_snapshots: {
        premium_interactions: detail(0, 0, false, false),
        completions: detail(2000, 500),
        chat: detail(200, 200),
      },
    });

    const { result } = renderHook(() => useCopilotQuota("acc-free"), {
      wrapper,
    });
    await waitFor(() => expect(result.current.data).toBeDefined());

    expect(result.current.data!.plan).toBe("Free");
    const tiers = result.current.data!.tiers;
    expect(tiers.map((tier) => [tier.name, tier.included])).toEqual([
      ["premium", false],
      ["completions", true],
      ["chat", true],
    ]);
    expect(tiers[1]).toMatchObject({
      remaining: 500,
      entitlement: 2000,
      utilization: 75,
    });
  });

  it("drops a zero-entitlement quota when the response has no has_quota", async () => {
    copilotGetUsageForAccount.mockResolvedValue({
      copilot_plan: "individual",
      quota_reset_date: "2026-12-01",
      quota_snapshots: {
        premium_interactions: {
          entitlement: 0,
          remaining: 0,
          percent_remaining: 0,
          unlimited: false,
        },
        completions: detail(2000, 2000),
        chat: detail(0, 0, true),
      },
    });

    const { result } = renderHook(() => useCopilotQuota("acc-old"), {
      wrapper,
    });
    await waitFor(() => expect(result.current.data).toBeDefined());

    expect(result.current.data!.tiers.map((tier) => tier.name)).toEqual([
      "completions",
    ]);
  });

  it("only keeps premium requests on paid plans", async () => {
    copilotGetUsageForAccount.mockResolvedValue({
      copilot_plan: "individual_max",
      quota_reset_date: "2026-12-01",
      quota_snapshots: {
        premium_interactions: detail(20000, 20000),
        completions: detail(0, 0, true),
        chat: detail(0, 0, true),
      },
    });

    const { result } = renderHook(() => useCopilotQuota("acc-max"), {
      wrapper,
    });
    await waitFor(() => expect(result.current.data).toBeDefined());

    expect(result.current.data!.tiers.map((tier) => tier.name)).toEqual([
      "premium",
    ]);
  });
});

// Copilot 额度和别的官方账号额度一样经 useQuotaQuery 发请求：每次带上是谁发起的，后端的
// 统一刷新入口据此决定要不要真的去查
describe("useCopilotQuota goes through the quota refresh entry", () => {
  const usage = {
    copilot_plan: "individual",
    access_type_sku: "monthly_subscriber_quota",
    quota_reset_date: "2026-12-01",
    quota_snapshots: {
      premium_interactions: detail(300, 180),
      completions: detail(0, 0, true),
      chat: detail(0, 0, true),
    },
  };

  it("tells the backend who asked: auto on its own, manual on a refresh click", async () => {
    copilotGetUsageForAccount.mockReset().mockResolvedValue(usage);
    copilotGetUsage.mockReset().mockResolvedValue(usage);

    const bound = renderHook(() => useCopilotQuota("acc"), { wrapper });
    await waitFor(() => expect(bound.result.current.data).toBeDefined());
    expect(copilotGetUsageForAccount).toHaveBeenLastCalledWith("acc", "auto");
    await act(async () => {
      await bound.result.current.refetch();
    });
    expect(copilotGetUsageForAccount).toHaveBeenLastCalledWith("acc", "manual");

    // 没绑账号：授权中心的默认账号
    const unbound = renderHook(() => useCopilotQuota(null), { wrapper });
    await waitFor(() => expect(unbound.result.current.data).toBeDefined());
    expect(copilotGetUsage).toHaveBeenLastCalledWith("auto");
  });

  it("shares one cache entry between a card and the Auth Center row", () => {
    expect(copilotQuotaKey("acc")).toEqual(["copilot", "quota", "acc"]);
    expect(copilotQuotaKey(null)).toEqual(["copilot", "quota", "default"]);
  });

  it("turns raw usage into the same quota whether it came from the command or an event", () => {
    const quota = copilotQuotaFromUsage(usage, 42);
    expect(quota).toMatchObject({
      success: true,
      plan: "Pro",
      resetDate: "2026-12-01",
      queriedAt: 42,
    });
    expect(quota.tiers).toEqual([
      expect.objectContaining({
        name: "premium",
        utilization: 40,
        included: true,
      }),
    ]);
  });
});

describe("copilotPlanLabel", () => {
  it("reads Free and Student from the SKU before copilot_plan", () => {
    expect(copilotPlanLabel("free_limited_copilot", "individual")).toBe("Free");
    expect(copilotPlanLabel("free_educational_quota", "individual")).toBe(
      "Student",
    );
    expect(copilotPlanLabel("monthly_subscriber_quota", "individual")).toBe(
      "Pro",
    );
    expect(
      copilotPlanLabel("plus_monthly_subscriber_quota", "individual_pro"),
    ).toBe("Pro+");
    expect(
      copilotPlanLabel("max_monthly_subscriber_quota", "individual_max"),
    ).toBe("Max");
    expect(copilotPlanLabel("copilot_business_seat", "business")).toBe(
      "Business",
    );
  });

  it("does not call an individual plan Pro without a SKU", () => {
    // Free 的 copilot_plan 也是 individual，旧版后端不带 SKU 时认不出
    expect(copilotPlanLabel(undefined, "individual")).toBeNull();
    expect(copilotPlanLabel(undefined, "individual_max")).toBe("Max");
    expect(copilotPlanLabel("something_new", "something_new")).toBeNull();
  });
});

describe("copilotQuotaRows", () => {
  const tier = (
    name: CopilotQuotaTier["name"],
    entitlement: number,
    remaining: number,
  ): CopilotQuotaTier => ({
    name,
    entitlement,
    remaining,
    utilization: ((entitlement - remaining) / entitlement) * 100,
    resetsAt: "2026-12-01",
    included: true,
  });

  it("puts remaining and total counts in the hover detail", () => {
    const rows = copilotQuotaRows(
      t,
      [tier("premium", 20000, 19500), tier("completions", 2000, 500)],
      { display: "left", locale: "en-US" },
    );

    expect(rows.map((row) => row.label)).toEqual([
      "subscription.copilotPremium",
      "subscription.copilotCompletions",
    ]);
    expect(rows[0].line.detail).toBe(
      'subscription.copilotCount {"remaining":"19,500","total":"20,000"}',
    );
    expect(rows[1].line.detail).toBe(
      'subscription.copilotCount {"remaining":"500","total":"2,000"}',
    );
  });

  it("writes a not-included tier as a caption with an empty value", () => {
    const [row] = copilotQuotaRows(
      t,
      [
        {
          name: "premium",
          entitlement: 0,
          remaining: 0,
          utilization: 0,
          resetsAt: "2026-12-01",
          included: false,
        },
      ],
      { display: "left", locale: "en-US" },
    );

    expect(row.label).toBe("subscription.copilotPremium");
    expect(row.line).toMatchObject({
      caption: "subscription.copilotNotIncluded",
      value: "",
      tone: "normal",
    });
  });

  it("puts the plan name before the counts when given", () => {
    const [row] = copilotQuotaRows(t, [tier("premium", 50, 50)], {
      display: "left",
      locale: "en-US",
      plan: "free",
    });

    expect(row.line.detail).toBe(
      'free · subscription.copilotCount {"remaining":"50","total":"50"}',
    );
  });
});
