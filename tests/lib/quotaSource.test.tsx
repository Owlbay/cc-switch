import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import type { ManagedAuthStatus } from "@/lib/api";
import {
  providerQuotaSourcesQueryOptions,
  useProviderQuotaSource,
  useQuotaSourcePending,
  useQuotaSourceSync,
} from "@/lib/query/quotaSource";
import { isCopilotProxyCard } from "@/utils/providerCapabilities";
import type { Provider } from "@/types";
import { quotaCardPlanQuery } from "@/components/quota/quotaRegistry";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaSource } from "../utils/quotaSource";

const wrapperFor =
  (client: ReturnType<typeof createTestQueryClient>) =>
  ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );

const status = (
  accountIds: string[],
  defaultAccountId: string | null,
): ManagedAuthStatus => ({
  provider: "codex_oauth",
  authenticated: accountIds.length > 0,
  default_account_id: defaultAccountId,
  accounts: accountIds.map((id) => ({
    id,
    provider: "codex_oauth",
    login: `${id}@example.test`,
    avatar_url: null,
    authenticated_at: 0,
    is_default: id === defaultAccountId,
    github_domain: "",
    requires_reauth: false,
  })),
});

describe("quotaCardPlanQuery", () => {
  it("reads the plan from the same cache entry the quota component fills", () => {
    const key = (
      display: Parameters<typeof quotaSource>[0],
      appId = "claude" as const,
    ) => quotaCardPlanQuery(appId, quotaSource(display))?.queryKey ?? null;

    expect(key({ kind: "copilot", accountId: "gh-1" })).toEqual([
      "copilot",
      "quota",
      "gh-1",
    ]);
    // 没绑账号的卡和额度组件一样用 "default" 占位
    expect(key({ kind: "copilot", accountId: null })).toEqual([
      "copilot",
      "quota",
      "default",
    ]);
    expect(key({ kind: "codexAccount", accountId: null })).toEqual([
      "codex_oauth",
      "quota",
      "default",
    ]);
    expect(key({ kind: "xaiAccount", accountId: "xai-1" })).toEqual([
      "xai_oauth",
      "quota",
      "xai-1",
    ]);
    expect(key({ kind: "kimi", accountId: "managed:kimi" })).toEqual([
      "kimi_oauth",
      "quota",
      "managed:kimi",
    ]);
    expect(key({ kind: "agyAccount", accountId: "sub-b" })).toEqual([
      "agy_oauth",
      "quota",
      "sub-b",
    ]);
    expect(
      quotaCardPlanQuery("grokbuild", quotaSource({ kind: "clientLogin" }))
        ?.queryKey,
    ).toEqual(["subscription", "quota", "grokbuild"]);
  });

  it("has no plan to read for Claude's default login, scripts, or no source", () => {
    expect(
      quotaCardPlanQuery("claude", quotaSource({ kind: "clientLogin" })),
    ).toBe(null);
    expect(
      quotaCardPlanQuery(
        "claude",
        quotaSource({ kind: "claudeAccount", accountId: "a" }),
      ),
    ).toBe(null);
    expect(
      quotaCardPlanQuery(
        "claude",
        quotaSource({ kind: "script", multiPlan: true }),
      ),
    ).toBe(null);
    expect(quotaCardPlanQuery("claude", null)).toBe(null);
  });

  it("picks the Copilot plan from its own quota shape", () => {
    const query = quotaCardPlanQuery(
      "claude",
      quotaSource({ kind: "copilot", accountId: null }),
    );
    expect(query?.pick?.({ plan: "Pro+" })).toBe("Pro+");
  });
});

describe("provider quota sources query", () => {
  it("returns the card's source, and null for cards the backend does not list or query", async () => {
    const copilot = quotaSource({ kind: "copilot", accountId: null });
    server.use(
      http.post("http://tauri.local/get_provider_quota_sources", () =>
        HttpResponse.json({ a: copilot, b: null }),
      ),
    );
    const client = createTestQueryClient();
    const wrapper = wrapperFor(client);

    const { result: a } = renderHook(
      () => useProviderQuotaSource("claude", "a"),
      { wrapper },
    );
    expect(a.current).toBe(null);
    await waitFor(() => expect(a.current).toEqual(copilot));

    for (const id of ["b", "missing"]) {
      const { result } = renderHook(
        () => useProviderQuotaSource("claude", id),
        { wrapper },
      );
      expect(result.current).toBe(null);
    }
  });

  it("is invalidated together with the provider list", async () => {
    const client = createTestQueryClient();
    const { queryKey } = providerQuotaSourcesQueryOptions("claude");
    client.setQueryData(queryKey, {});

    await client.invalidateQueries({
      queryKey: ["providers", "claude"],
      refetchType: "none",
    });

    expect(client.getQueryState(queryKey)?.isInvalidated).toBe(true);
  });
});

describe("useQuotaSourceSync", () => {
  const setup = () => {
    const client = createTestQueryClient();
    const sources = ["claude", "codex"].map(
      (app) => providerQuotaSourcesQueryOptions(app as "claude").queryKey,
    );
    for (const key of sources) client.setQueryData(key, {});
    // 供应商列表本身不该跟着失效
    client.setQueryData(["providers", "claude"], { providers: {} });
    renderHook(() => useQuotaSourceSync(), { wrapper: wrapperFor(client) });
    const invalidated = () =>
      sources.map((key) => client.getQueryState(key)?.isInvalidated);
    return { client, invalidated };
  };
  const statusKey = ["managed-auth-status", "codex_oauth"];

  it("re-resolves every app's sources when the default account changes", async () => {
    const { client, invalidated } = setup();

    // 第一次读到账号状态不算变化
    client.setQueryData(statusKey, status(["a", "b"], "a"));
    expect(invalidated()).toEqual([false, false]);
    // 同样的状态再读一遍（轮询）也不算
    client.setQueryData(statusKey, status(["a", "b"], "a"));
    expect(invalidated()).toEqual([false, false]);

    client.setQueryData(statusKey, status(["a", "b"], "b"));
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
    expect(client.getQueryState(["providers", "claude"])?.isInvalidated).toBe(
      false,
    );
  });

  it("re-resolves when an account is added or removed", async () => {
    const { client, invalidated } = setup();
    client.setQueryData(statusKey, status([], null));
    client.setQueryData(statusKey, status(["a"], "a"));
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
  });

  it("re-resolves when the Copilot CLI signs in as another account", async () => {
    const { client, invalidated } = setup();
    const cliKey = ["copilot", "cli-signed-in-account"];
    client.setQueryData(cliKey, { login: "octo", accountId: "1" });
    expect(invalidated()).toEqual([false, false]);
    client.setQueryData(cliKey, { login: "hubot", accountId: "2" });
    await waitFor(() => expect(invalidated()).toEqual([true, true]));
  });

  it("ignores queries that have nothing to do with accounts", () => {
    const { client, invalidated } = setup();
    client.setQueryData(["settings"], { a: 1 });
    client.setQueryData(["settings"], { a: 2 });
    expect(invalidated()).toEqual([false, false]);
  });
});

describe("quota sources that fail to load", () => {
  const failing = () => {
    let calls = 0;
    server.use(
      http.post("http://tauri.local/get_provider_quota_sources", () => {
        calls += 1;
        return HttpResponse.json("backend unavailable", { status: 500 });
      }),
    );
    return () => calls;
  };

  it("retries a bounded number of times, then logs the failure once per app", async () => {
    const calls = failing();
    const error = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const client = createTestQueryClient();
      const { queryKey, retry } = providerQuotaSourcesQueryOptions("claude");
      expect(retry).toBe(3);
      // 重试间隔在测试里压到 0，次数照旧
      client.setQueryDefaults(queryKey, { retryDelay: 0 });
      renderHook(() => useQuotaSourceSync(), { wrapper: wrapperFor(client) });
      const pending = renderHook(
        () => ({
          source: useProviderQuotaSource("claude", "a"),
          pending: useQuotaSourcePending("claude", "a"),
        }),
        { wrapper: wrapperFor(client) },
      );
      await waitFor(() =>
        expect(client.getQueryState(queryKey)?.status).toBe("error"),
      );
      expect(calls()).toBe(4);
      expect(pending.result.current).toEqual({ source: null, pending: true });
      const logged = () =>
        error.mock.calls.filter((call) =>
          String(call[0]).includes("quota sources for claude"),
        );
      expect(logged()).toHaveLength(1);

      // 之后再失败不重复记
      await client.refetchQueries({ queryKey }).catch(() => undefined);
      await waitFor(() => expect(calls()).toBe(8));
      expect(logged()).toHaveLength(1);

      // 成功一次之后再失败，重新记
      server.use(
        http.post("http://tauri.local/get_provider_quota_sources", () =>
          HttpResponse.json({ a: null }),
        ),
      );
      await client.refetchQueries({ queryKey });
      await waitFor(() =>
        expect(pending.result.current).toEqual({
          source: null,
          pending: false,
        }),
      );
      failing();
      await client.refetchQueries({ queryKey }).catch(() => undefined);
      await waitFor(() => expect(logged()).toHaveLength(2));
    } finally {
      error.mockRestore();
    }
  });

  it("falls back to the card's own data for the Copilot check until the source arrives", () => {
    const card = (meta: Provider["meta"]): Provider => ({
      id: "p",
      name: "P",
      settingsConfig: {},
      meta,
    });
    const byTemplate = card({
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
        templateType: "github_copilot",
      },
    });
    const byType = card({ providerType: "github_copilot" });
    const relay = card({});
    const copilot = quotaSource({ kind: "copilot", accountId: null });
    const script = quotaSource({ kind: "script", multiPlan: true });

    // 来源没返回：按卡上存的认（和来源解析之前的首帧一致）
    expect(isCopilotProxyCard("claude", byTemplate, undefined)).toBe(true);
    expect(isCopilotProxyCard("claude", byType, undefined)).toBe(true);
    expect(isCopilotProxyCard("claude", relay, undefined)).toBe(false);
    // 来源返回后以来源为准
    expect(isCopilotProxyCard("claude", relay, copilot)).toBe(true);
    expect(isCopilotProxyCard("claude", byTemplate, copilot)).toBe(true);
    expect(isCopilotProxyCard("claude", byTemplate, script)).toBe(false);
    expect(isCopilotProxyCard("claude", byTemplate, null)).toBe(false);
    // 声明了类型的卡不看来源
    expect(isCopilotProxyCard("claude", byType, null)).toBe(true);
    // Copilot CLI 自己的卡不是反代卡
    expect(isCopilotProxyCard("copilot", byType, copilot)).toBe(false);
    expect(isCopilotProxyCard("copilot", byTemplate, undefined)).toBe(false);
  });
});
