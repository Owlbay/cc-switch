import type { ReactNode } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import UsageScriptModal from "@/components/UsageScriptModal";
import type { Provider, UsageScript } from "@/types";
import type { AppId } from "@/lib/api/types";
import { toast } from "@/lib/toast";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  seedResolvedCard,
  type QuotaFixtureRuntime,
} from "../utils/quotaSource";

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: ReactNode;
    footer?: ReactNode;
  }) =>
    isOpen ? (
      <div>
        <div>{children}</div>
        <div>{footer}</div>
      </div>
    ) : null,
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea data-testid="usage-script-code" value={value} readOnly />
  ),
}));

const provider: Provider = {
  id: "sub2api-site",
  name: "Example Sub2API",
  settingsConfig: {
    env: {
      ANTHROPIC_BASE_URL: "https://api.example.com",
      ANTHROPIC_AUTH_TOKEN: "sk-test",
    },
  },
  meta: {
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "({ request: { url: '' }, extractor: function () { return {}; } })",
    },
  },
};

/**
 * 打开一张夹具卡的用量配置弹窗。这张卡给哪些模板、默认开不开、「测试」查哪份来源，都取后端
 * 对它算出的那份（`tests/config/quotaSources.json`），和应用里随列表下发的一样。
 */
function renderCardModal(
  appId: AppId,
  card: Provider,
  options: {
    onSave?: (script: UsageScript) => void;
    runtime?: QuotaFixtureRuntime;
  } = {},
) {
  const client = createTestQueryClient();
  seedResolvedCard(client, appId, card, options.runtime);
  render(
    <QueryClientProvider client={client}>
      <UsageScriptModal
        provider={card}
        appId={appId}
        isOpen
        onClose={() => {}}
        onSave={options.onSave ?? (() => {})}
      />
    </QueryClientProvider>,
  );
  return client;
}

const testButton = () =>
  screen.getByRole("button", { name: "usageScript.testScript" });

function renderModal(
  onSave: (script: UsageScript) => void,
  usageScript?: UsageScript,
) {
  const client = createTestQueryClient();
  render(
    <QueryClientProvider client={client}>
      <UsageScriptModal
        provider={
          usageScript
            ? { ...provider, meta: { usage_script: usageScript } }
            : provider
        }
        appId="claude"
        isOpen
        onClose={() => {}}
        onSave={onSave}
      />
    </QueryClientProvider>,
  );
}

describe("UsageScriptModal Sub2API template", () => {
  it("fills the /v1/usage script and saves it as the sub2api template", async () => {
    const onSave = vi.fn();
    renderModal(onSave);

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateSub2API" }),
    );

    const code = (
      screen.getByTestId("usage-script-code") as HTMLTextAreaElement
    ).value;
    expect(code).toContain('+ "/v1/usage"');
    expect(code).toContain("Bearer {{apiKey}}");
    // 与通用模板一样只用 API Key 和地址，不显示访问令牌、用户 ID
    expect(screen.getByLabelText(/API Key/)).toBeInTheDocument();
    expect(
      screen.queryByLabelText("usageScript.accessToken"),
    ).not.toBeInTheDocument();

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api", code }),
    );
  });

  it("reopens a script saved with the sub2api template as that template", async () => {
    const onSave = vi.fn();
    renderModal(onSave, {
      ...provider.meta!.usage_script!,
      templateType: "sub2api",
    });

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api" }),
    );
  });
});

describe("UsageScriptModal official subscription hint", () => {
  // agy 的额度靠它自己的 /usage 命令查，不读登录凭据
  it("explains Antigravity's quota check instead of reading OAuth credentials", () => {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "agy-official",
            name: "Google Official",
            category: "official",
            settingsConfig: { env: {}, config: {} },
            meta: {
              usage_script: {
                enabled: true,
                language: "javascript",
                code: "",
                templateType: "official_subscription",
              },
            },
          }}
          appId="agy"
          isOpen
          onClose={() => {}}
          onSave={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(
      screen.getByText("usageScript.officialSubscriptionHintAgy"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("usageScript.officialSubscriptionHint"),
    ).not.toBeInTheDocument();
  });
});

describe("UsageScriptModal Claude official card bound to an account", () => {
  // 卡片和托盘在没保存开关时默认查这个号的额度，配置页也要显示为已开
  it("shows usage enabled by default when nothing was saved", async () => {
    const onSave = vi.fn();
    renderCardModal(
      "claude",
      {
        id: "claude-bound",
        name: "Claude Official",
        category: "official",
        settingsConfig: { env: {} },
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "claude_official",
            accountId: "acct-1",
          },
        },
      },
      { onSave },
    );

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
      }),
    );
  });
});

describe("UsageScriptModal Grok official card bound to an xAI account", () => {
  const grokProvider: Provider = {
    id: "grok-bound",
    name: "Grok Official",
    category: "official",
    settingsConfig: {},
    meta: {
      authBinding: {
        source: "managed_account",
        authProvider: "xai_oauth",
        accountId: "xai-acct-1",
      },
    },
  };

  // 卡片和托盘在没保存开关时默认查这个号的额度，配置页也要显示为已开
  it("shows usage enabled by default when nothing was saved", async () => {
    const onSave = vi.fn();
    renderCardModal("grokbuild", grokProvider, { onSave });

    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
      }),
    );
  });

  // 测试要查绑定的 xAI 账号，不能去读 ~/.grok/auth.json 当前登录的号
  it("tests the bound xAI account's quota and caches it under that account", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const quota = {
      tool: "grokbuild",
      credentialStatus: "valid",
      credentialMessage: null,
      success: true,
      tiers: [{ name: "weekly", utilization: 42, resetsAt: null }],
      extraUsage: null,
      error: null,
      queriedAt: 1,
    } as unknown as Awaited<ReturnType<typeof subscriptionApi.getQuota>>;
    const getXaiOauthQuota = vi
      .spyOn(subscriptionApi, "getXaiOauthQuota")
      .mockResolvedValue(quota);
    const getQuota = vi
      .spyOn(subscriptionApi, "getQuota")
      .mockResolvedValue(quota);

    try {
      const client = renderCardModal("grokbuild", grokProvider);

      await userEvent.click(testButton());

      expect(getXaiOauthQuota).toHaveBeenCalledWith("xai-acct-1", "manual");
      expect(getQuota).not.toHaveBeenCalled();
      expect(client.getQueryData(["xai_oauth", "quota", "xai-acct-1"])).toBe(
        quota,
      );
      expect(
        client.getQueryData(["subscription", "quota", "grokbuild"]),
      ).toBeUndefined();
    } finally {
      getXaiOauthQuota.mockRestore();
      getQuota.mockRestore();
    }
  });
});

// 「测试」查哪个账号由后端随卡片下发，发的是卡片上那条额度查询（同一个键、同一条命令），
// 结果写进卡片读的缓存。弹窗不自己按卡上的绑定挑命令、拼键
describe("UsageScriptModal tests the quota source the backend resolved", () => {
  const subscriptionQuota = {
    tool: "agy",
    credentialStatus: "valid",
    credentialMessage: null,
    success: true,
    tiers: [{ name: "weekly", utilization: 42, resetsAt: null }],
    extraUsage: null,
    error: null,
    queriedAt: 1,
  };
  const official = (templateType: string) => ({
    enabled: true,
    language: "javascript" as const,
    code: "",
    templateType: templateType as "official_subscription",
  });

  it("queries the bound Antigravity account, not the client login", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const quota = subscriptionQuota as unknown as Awaited<
      ReturnType<typeof subscriptionApi.getQuota>
    >;
    const getAgyAccountQuota = vi
      .spyOn(subscriptionApi, "getAgyAccountQuota")
      .mockResolvedValue(quota);
    const getQuota = vi
      .spyOn(subscriptionApi, "getQuota")
      .mockResolvedValue(quota);
    const success = vi.spyOn(toast, "success").mockImplementation(() => "");
    try {
      const client = renderCardModal("agy", {
        id: "official",
        name: "Google Official",
        category: "official",
        settingsConfig: { config: {} },
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "agy_oauth",
            accountId: "sub-b",
          },
          usage_script: official("official_subscription"),
        },
      });

      await userEvent.click(testButton());

      expect(getAgyAccountQuota).toHaveBeenCalledWith("sub-b", "manual");
      expect(getQuota).not.toHaveBeenCalled();
      expect(client.getQueryData(["agy_oauth", "quota", "sub-b"])).toBe(quota);
      expect(success).toHaveBeenCalledWith(
        "usageScript.testSuccessweekly: 42%",
        expect.anything(),
      );
    } finally {
      getAgyAccountQuota.mockRestore();
      getQuota.mockRestore();
      success.mockRestore();
    }
  });

  it("queries the client login on an official card without an account", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const quota = subscriptionQuota as unknown as Awaited<
      ReturnType<typeof subscriptionApi.getQuota>
    >;
    const getQuota = vi
      .spyOn(subscriptionApi, "getQuota")
      .mockResolvedValue(quota);
    try {
      const client = renderCardModal("claude", {
        id: "claude-official",
        name: "Claude Official",
        category: "official",
        settingsConfig: { env: {} },
        meta: { usage_script: official("official_subscription") },
      });

      await userEvent.click(testButton());

      expect(getQuota).toHaveBeenCalledWith("claude", "manual");
      expect(client.getQueryData(["subscription", "quota", "claude"])).toBe(
        quota,
      );
    } finally {
      getQuota.mockRestore();
    }
  });

  const copilotCliCard = (meta: Provider["meta"]): Provider => ({
    id: meta?.authBinding ? "copilot-cli-bound" : "copilot-cli-unbound",
    name: "GitHub Copilot",
    category: "official",
    settingsConfig: { env: { COPILOT_MODEL: "gpt-5" } },
    meta,
  });
  const usage = {
    copilot_plan: "individual_pro",
    quota_reset_date: "2026-12-01",
    quota_snapshots: {
      premium_interactions: {
        entitlement: 300,
        remaining: 120,
        percent_remaining: 40,
        unlimited: false,
      },
    },
  };

  // 没绑账号的 Copilot CLI 官方卡跟着 CLI 当前登录的号：是哪个号由后端解析好
  it("queries the Copilot account the CLI is signed in with", async () => {
    const copilotApi = await import("@/lib/api/copilot");
    const forAccount = vi
      .spyOn(copilotApi, "copilotGetUsageForAccount")
      .mockResolvedValue(
        usage as unknown as Awaited<
          ReturnType<typeof copilotApi.copilotGetUsageForAccount>
        >,
      );
    const success = vi.spyOn(toast, "success").mockImplementation(() => "");
    try {
      const client = renderCardModal(
        "copilot",
        copilotCliCard({ usage_script: official("custom") }),
        { runtime: "signedIn" },
      );

      await userEvent.click(testButton());

      expect(forAccount).toHaveBeenCalledWith("gh-cli", "manual");
      expect(client.getQueryData(["copilot", "quota", "gh-cli"])).toMatchObject(
        { success: true, plan: "Pro+" },
      );
      expect(success).toHaveBeenCalledWith(
        "usageScript.testSuccess[Pro+] usage.remaining 120/300 (usageScript.resetDate: 2026-12-01)",
        expect.anything(),
      );
    } finally {
      forAccount.mockRestore();
      success.mockRestore();
    }
  });

  it("explains instead of querying when Copilot CLI is not signed in", async () => {
    const copilotApi = await import("@/lib/api/copilot");
    const forAccount = vi.spyOn(copilotApi, "copilotGetUsageForAccount");
    const anyAccount = vi.spyOn(copilotApi, "copilotGetUsage");
    const error = vi.spyOn(toast, "error").mockImplementation(() => "");
    try {
      renderCardModal(
        "copilot",
        copilotCliCard({ usage_script: official("custom") }),
      );

      await userEvent.click(testButton());

      expect(forAccount).not.toHaveBeenCalled();
      expect(anyAccount).not.toHaveBeenCalled();
      expect(error).toHaveBeenCalledWith(
        "usageScript.testFailed: copilot.quota.notSignedIn",
        expect.anything(),
      );
    } finally {
      forAccount.mockRestore();
      anyAccount.mockRestore();
      error.mockRestore();
    }
  });

  // 第三方卡上存着官方订阅模板：「测试」直接查这个应用的客户端登录，不看卡上存的开关
  // （存的开关关着、在弹窗里刚打开还没保存时，测试照样能查）
  it.each([true, false])(
    "queries the client login for a third-party card saved with the official template (enabled=%s)",
    async (enabled) => {
      const { subscriptionApi } = await import("@/lib/api/subscription");
      const { usageApi } = await import("@/lib/api");
      const quota = subscriptionQuota as unknown as Awaited<
        ReturnType<typeof subscriptionApi.getQuota>
      >;
      const getQuota = vi
        .spyOn(subscriptionApi, "getQuota")
        .mockResolvedValue(quota);
      const scriptQuery = vi.spyOn(usageApi, "query");
      const success = vi.spyOn(toast, "success").mockImplementation(() => "");
      try {
        const client = renderCardModal("claude", {
          id: "relay-official-template",
          name: "Relay",
          category: "third_party",
          settingsConfig: {
            env: { ANTHROPIC_BASE_URL: "https://relay.example" },
          },
          meta: {
            usage_script: { ...official("official_subscription"), enabled },
          },
        });

        if (!enabled) {
          // 开关关着时「测试」不可点：先在弹窗里打开（还没保存），第一次打开要确认一次
          await userEvent.click(screen.getByRole("switch"));
          await userEvent.click(
            screen.getByRole("button", { name: "confirm.usage.confirm" }),
          );
        }
        await userEvent.click(testButton());

        expect(getQuota).toHaveBeenCalledWith("claude", "manual");
        expect(scriptQuery).not.toHaveBeenCalled();
        expect(client.getQueryData(["subscription", "quota", "claude"])).toBe(
          quota,
        );
        expect(success).toHaveBeenCalledWith(
          "usageScript.testSuccessweekly: 42%",
          expect.anything(),
        );
      } finally {
        getQuota.mockRestore();
        scriptQuery.mockRestore();
        success.mockRestore();
      }
    },
  );
});

/**
 * Oh My Pi has its own `AppId` ("omp"), so it never matched the `pi` branch
 * and both built-in tests reported "API key is empty" on an omp card. The
 * provider key and base URL must reach the balance API like they do for Pi.
 */
describe("UsageScriptModal Oh My Pi credentials", () => {
  it("passes the omp provider's key and base URL to the balance test", async () => {
    const getBalance = vi.fn().mockResolvedValue({ success: true, data: [] });
    vi.doMock("@/lib/api/subscription", () => ({
      subscriptionApi: { getBalance },
    }));
    const { default: Modal } = await import("@/components/UsageScriptModal");
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <Modal
          provider={{
            id: "cc-switch-demo",
            name: "Demo",
            // A base URL the balance template recognises, so the test reaches
            // `getBalance` instead of stopping at the template picker.
            settingsConfig: {
              baseUrl: "https://api.deepseek.com/v1",
              apiKey: "sk-omp",
              api: "openai-completions",
            },
          }}
          appId="omp"
          isOpen
          onClose={() => {}}
          onSave={() => {}}
        />
      </QueryClientProvider>,
    );

    // The usage query is off by default; enabling it asks for confirmation once.
    await userEvent.click(screen.getByRole("switch"));
    await userEvent.click(
      screen.getByRole("button", { name: "confirm.usage.confirm" }),
    );
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.testScript" }),
    );

    expect(getBalance).toHaveBeenCalledWith(
      "https://api.deepseek.com/v1",
      "sk-omp",
    );
  });
});

describe("UsageScriptModal DeepSeek Harness credentials", () => {
  const dshProvider: Provider = {
    id: "deepseek-dsh",
    name: "DeepSeek",
    settingsConfig: {
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKey: "sk-test-dsh",
      },
      models: {},
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  function renderDshModal() {
    const client = createTestQueryClient();
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={dshProvider}
          appId="dsh"
          isOpen
          onClose={() => {}}
          onSave={() => {}}
        />
      </QueryClientProvider>,
    );
  }

  it("detects the official balance template from the DSH provider endpoint", () => {
    renderDshModal();

    expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-script-code")).not.toBeInTheDocument();
  });

  it("passes the saved DSH key and normalized endpoint to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      renderDshModal();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-dsh",
      );
    } finally {
      getBalance.mockRestore();
    }
  });

  it("shows inherited DSH credentials in the custom template variables", async () => {
    renderDshModal();
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateCustom" }),
    );

    expect(screen.getByText("https://api.deepseek.com/v1")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "apiKeyInput.show" }),
    );
    expect(screen.getByText("sk-test-dsh")).toBeInTheDocument();
  });
});

describe("UsageScriptModal WorkBuddy credentials", () => {
  const workbuddyProvider: Provider = {
    id: "workbuddy-deepseek",
    name: "DeepSeek",
    settingsConfig: {
      models: [
        {
          id: "deepseek-chat",
          url: "https://api.deepseek.com/v1/chat/completions",
          apiKey: "sk-test-workbuddy",
        },
      ],
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  it("passes the model's key and endpoint without /chat/completions to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={workbuddyProvider}
            appId="workbuddy"
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
      expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-workbuddy",
      );
    } finally {
      getBalance.mockRestore();
    }
  });
});

describe("UsageScriptModal CodeBuddy credentials", () => {
  const codebuddyProvider: Provider = {
    id: "codebuddy-deepseek",
    name: "DeepSeek",
    settingsConfig: {
      id: "deepseek-chat",
      name: "DeepSeek",
      vendor: "DeepSeek",
      url: "https://api.deepseek.com/v1/chat/completions",
      apiKey: "sk-test-codebuddy",
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };

  it("passes the entry's key and endpoint without /chat/completions to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });

    try {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={codebuddyProvider}
            appId="codebuddy"
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
      expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );

      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-codebuddy",
      );
    } finally {
      getBalance.mockRestore();
    }
  });
});

describe.each([
  {
    appId: "mcode" as const,
    settingsConfig: {
      kind: "custom",
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKey: "sk-test-mcode",
      },
      models: {},
    },
    apiKey: "sk-test-mcode",
  },
  {
    appId: "kimi" as const,
    settingsConfig: {
      provider: {
        type: "openai",
        base_url: "https://api.deepseek.com/v1/",
        api_key: "sk-test-kimi",
      },
    },
    apiKey: "sk-test-kimi",
  },
])(
  "UsageScriptModal $appId credentials",
  ({ appId, settingsConfig, apiKey }) => {
    function renderAppModal() {
      const client = createTestQueryClient();
      render(
        <QueryClientProvider client={client}>
          <UsageScriptModal
            provider={{
              id: `deepseek-${appId}`,
              name: "DeepSeek",
              settingsConfig,
              meta: {
                usage_script: {
                  enabled: true,
                  language: "javascript",
                  code: "",
                },
              },
            }}
            appId={appId}
            isOpen
            onClose={() => {}}
            onSave={() => {}}
          />
        </QueryClientProvider>,
      );
    }

    it("passes the saved key and normalized endpoint to the balance test", async () => {
      const { subscriptionApi } = await import("@/lib/api/subscription");
      const getBalance = vi
        .spyOn(subscriptionApi, "getBalance")
        .mockResolvedValue({
          success: true,
          data: [{ isValid: true, remaining: 1, unit: "CNY" }],
        });

      try {
        renderAppModal();
        // The DeepSeek endpoint auto-selects the official balance template.
        expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.testScript" }),
        );

        expect(getBalance).toHaveBeenCalledWith(
          "https://api.deepseek.com/v1",
          apiKey,
        );
      } finally {
        getBalance.mockRestore();
      }
    });

    it("shows inherited credentials in the custom template variables", async () => {
      renderAppModal();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateCustom" }),
      );

      expect(
        screen.getByText("https://api.deepseek.com/v1"),
      ).toBeInTheDocument();
      await userEvent.click(
        screen.getByRole("button", { name: "apiKeyInput.show" }),
      );
      expect(screen.getByText(apiKey)).toBeInTheDocument();
    });
  },
);
