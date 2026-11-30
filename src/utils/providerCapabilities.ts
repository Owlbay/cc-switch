import type { AppId } from "@/lib/api";
import type { Provider } from "@/types";
import {
  isOAuthProviderType,
  PROVIDER_TYPES,
  TEMPLATE_TYPES,
} from "@/config/constants";
import type { ProviderQuotaSource } from "@/lib/api/subscription";
import { appHas } from "@/config/appSpecs";
import { isCopilotByok, isCopilotOfficialCard } from "@/config/copilotConfig";
import { resolveManagedAccountId } from "@/lib/authBinding";
import {
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexWireApi,
  hasExplicitNonOpenAiCodexModelProvider,
  isCodexAnthropicWireApi,
  isCodexChatWireApi,
} from "@/utils/codexConfigUtils";

export const CODEX_OFFICIAL_PROVIDER_ID = "codex-official";
export const GROKBUILD_OFFICIAL_PROVIDER_ID = "grokbuild-official";

export type CodexOfficialIdentity =
  | "native_login"
  | "managed_account"
  | "api_key";

const nonEmptyString = (value: unknown): boolean =>
  typeof value === "string" && value.trim().length > 0;

function hasExplicitCodexThirdPartyUpstream(
  settings: Record<string, unknown>,
): boolean {
  const config = typeof settings.config === "string" ? settings.config : "";

  return (
    nonEmptyString(settings.baseUrl) ||
    nonEmptyString(settings.baseURL) ||
    nonEmptyString(settings.base_url) ||
    Boolean(extractCodexExperimentalBearerToken(config)) ||
    Boolean(extractCodexBaseUrl(config)) ||
    hasExplicitNonOpenAiCodexModelProvider(config)
  );
}

function hasStoredCodexApiKey(settings: Record<string, unknown>): boolean {
  const auth = settings.auth as Record<string, unknown> | undefined;
  return nonEmptyString(auth?.OPENAI_API_KEY);
}

export function resolveCodexOfficialIdentity(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): CodexOfficialIdentity | null {
  if (appId !== "codex") return null;

  const managedAccountId = resolveManagedAccountId(
    provider.meta,
    "codex_oauth",
  )?.trim();
  const hasFixedOfficialId = provider.id === CODEX_OFFICIAL_PROVIDER_ID;
  if (hasFixedOfficialId && provider.category === "official") {
    return managedAccountId ? "managed_account" : "native_login";
  }

  const settings = provider.settingsConfig as Record<string, unknown>;
  const auth = settings?.auth;
  const config = settings?.config;
  if (
    !auth ||
    typeof auth !== "object" ||
    Array.isArray(auth) ||
    (config != null && typeof config !== "string")
  ) {
    return null;
  }

  if (hasExplicitCodexThirdPartyUpstream(settings)) {
    return null;
  }

  if (managedAccountId) {
    return "managed_account";
  }
  if (hasStoredCodexApiKey(settings)) {
    return provider.category === "official" ? "api_key" : null;
  }
  return hasFixedOfficialId || provider.category === "official"
    ? "native_login"
    : null;
}

/**
 * 官方账号卡（对应后端 `codex_direct::is_official`）：Codex 早期绑定托管账号的官方卡
 * 没有 category，按身份认。
 */
export function isOfficialAccount(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  if (appId === "kimi") {
    const config = provider.settingsConfig.provider as
      | { type?: string; oauth?: { key?: unknown } }
      | undefined;
    return config?.type === "kimi" && nonEmptyString(config?.oauth?.key);
  }
  // Copilot CLI：没有自带模型（provider 节点）的卡用 Copilot 自己的 GitHub 登录
  if (appId === "copilot") return isCopilotOfficialCard(provider);
  return (
    provider.category === "official" ||
    resolveCodexOfficialIdentity(appId, provider) !== null
  );
}

const blankSetting = (value: unknown): boolean =>
  !value || (typeof value === "string" && value.trim() === "");

/**
 * 官方卡：直连官方、用客户端自己的登录或授权中心的官方账号，没有自定义地址 / API Key。
 * 和后端来源解析的 `is_official_card`（`services/quota/source.rs`）是同一个口径：卡片据此
 * 决定显示官方额度还是脚本额度。两边对 `tests/config/quotaSources.json` 里每张卡的结果由
 * `tests/utils/officialCard.test.ts` 逐张比对。和 {@link isOfficialAccount} 不完全相同。
 *
 * Grok Build 等其余应用不做配置启发式，只认 `category === "official"`：官方态在后端是
 * TOML 解析，这里无法忠实镜像，误判会让用量配置弹窗丢弃已保存的非官方脚本。
 */
export function isOfficialCard(
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
  appId: AppId,
): boolean {
  if (appId === "kimi") return isOfficialAccount(appId, provider);
  if (provider.category === "official") return true;
  if (appId === "copilot") return !isCopilotByok(provider.settingsConfig);

  const config = provider.settingsConfig as Record<string, any>;
  if (appId === "claude") return blankSetting(config?.env?.ANTHROPIC_BASE_URL);
  if (appId === "codex") {
    // 没有 API Key、也没有 bearer token：用 Codex CLI 自带的登录
    const bearerToken =
      typeof config?.config === "string"
        ? extractCodexExperimentalBearerToken(config.config)
        : undefined;
    return !bearerToken && blankSetting(config?.auth?.OPENAI_API_KEY);
  }
  if (appId === "gemini" || appId === "agy") {
    // 没有 GEMINI_API_KEY 也没有 GOOGLE_GEMINI_BASE_URL：Google 登录
    return (
      blankSetting(config?.env?.GEMINI_API_KEY) &&
      blankSetting(config?.env?.GOOGLE_GEMINI_BASE_URL)
    );
  }
  return false;
}

/** 这张卡能配官方订阅额度：应用有官方订阅额度，卡又是官方卡。 */
export function isOfficialSubscriptionCard(
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
  appId: AppId,
): boolean {
  return (
    appHas(appId, "officialSubscription") && isOfficialCard(provider, appId)
  );
}

/**
 * 能进故障转移队列（对应后端 `provider_router::provider_supports_failover`）：
 * Codex 官方账号卡靠客户端自己的登录走路由，不能和别家轮换。
 */
export function supportsFailover(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  return !supportsOfficialProxyTakeover(appId, provider);
}

/**
 * 能否做「检测连通」（对 base_url 的可达性探测）。
 *
 * 探测需要一个真实的上游地址，所以两类卡片不参与：
 * - 官方账号卡：base_url 故意留空，走客户端默认 / OAuth 端点；
 * - OMO / OMO Slim：`settings_config` 里只有 agents / categories 的模型映射，
 *   没有 `npm` 与 `options.baseURL`，后端无从解析探测目标。要测上游请到它引用的
 *   OpenCode 供应商卡片上测。
 */
export function supportsConnectivityCheck(
  appId: AppId,
  provider: Pick<Provider, "category">,
): boolean {
  if (
    appId === "mcode" ||
    appId === "dsh" ||
    appId === "kimi" ||
    appId === "workbuddy" ||
    appId === "codebuddy"
  )
    return false;
  return (
    provider.category !== "official" &&
    provider.category !== "omo" &&
    provider.category !== "omo-slim"
  );
}

/** Keep the UI capability rule aligned with the Rust takeover policy. */
export function supportsOfficialProxyTakeover(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  const identity = resolveCodexOfficialIdentity(appId, provider);
  if (!identity || identity === "api_key") return false;
  if (
    provider.id === CODEX_OFFICIAL_PROVIDER_ID ||
    identity === "managed_account"
  ) {
    return true;
  }
  return true;
}

/**
 * 供应商在指定应用下是否必须开启路由接管才能正常工作（badge 与切换警告共用的权威谓词）。
 *
 * 权威信号是 `providerType`：托管 OAuth 供应商的凭据由本地代理按请求注入
 * （见 `forwarder.rs`，注入发生在转发路径上，请求必须经过代理 = 接管当前应用），
 * 且后端按 providerType 强制托管认证/格式而**无视 apiFormat**。因此 apiFormat
 * 只是可能被用户改动或旧数据缺省的次要信号，OAuth 供应商一律以 providerType 判定。
 *
 * - Claude Desktop 的普通供应商按 direct/proxy 模式判定；托管 OAuth 没有
 *   direct 逃生口（后端同样拒绝），始终需要本地路由。
 * - claude / codex / grokbuild 的托管 OAuth 同样恒需路由；非 OAuth 则按
 *   各自原生格式及完整 URL 模式判断是否需要本地处理。
 */
export function providerNeedsRouting(
  appId: AppId,
  provider: Provider,
): boolean {
  if (isOfficialAccount(appId, provider)) return false;

  const isManagedOAuth = isOAuthProviderType(provider.meta?.providerType);

  // Desktop 普通供应商由表单模式决定；托管 OAuth 的 token 只能由代理注入。
  if (appId === "claude-desktop") {
    return isManagedOAuth || provider.meta?.claudeDesktopMode === "proxy";
  }

  if (appId !== "claude" && appId !== "codex" && appId !== "grokbuild") {
    return false;
  }

  // 托管 OAuth：凭据由代理注入，与 apiFormat 无关，必须接管。
  if (isManagedOAuth) return true;

  if (appId === "claude") {
    const fmt = provider.meta?.apiFormat;
    // Claude 原生是 Anthropic 格式，任何非 anthropic 格式都需要代理转换。
    return provider.meta?.isFullUrl === true || (!!fmt && fmt !== "anthropic");
  }

  if (appId === "codex" || appId === "grokbuild") {
    const fmt = provider.meta?.apiFormat;
    // Codex 原生是 Responses，仅 Chat / Anthropic 需要转换（Responses 直连）。
    if (
      provider.meta?.isFullUrl === true ||
      fmt === "openai_chat" ||
      fmt === "anthropic"
    )
      return true;
    const config = (provider.settingsConfig as Record<string, unknown>)?.config;
    return (
      typeof config === "string" &&
      (isCodexChatWireApi(extractCodexWireApi(config)) ||
        isCodexAnthropicWireApi(extractCodexWireApi(config)))
    );
  }

  return false;
}

/**
 * 这张卡是不是 Copilot 反代卡（副标题写 GitHub 账号、没有「配置用量查询」入口）。
 * 声明了类型的卡直接认；只靠用量模板认的卡，额度来源返回后以后端解析的结果为准，
 * 来源还没返回（首帧，或来源查询一直失败）时先按卡上存的模板认。
 *
 * `source`：`undefined` 表示来源还没返回，`null` 表示后端说这张卡不查额度。
 */
export function isCopilotProxyCard(
  appId: AppId,
  provider: Provider,
  source: ProviderQuotaSource | null | undefined,
): boolean {
  if (appId === "copilot") return false;
  if (provider.meta?.providerType === PROVIDER_TYPES.GITHUB_COPILOT) {
    return true;
  }
  if (source !== undefined) return source?.display.kind === "copilot";
  return (
    provider.meta?.usage_script?.templateType === TEMPLATE_TYPES.GITHUB_COPILOT
  );
}
