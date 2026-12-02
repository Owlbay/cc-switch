import { useRef } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import {
  QUOTA_STALE_AFTER_MS,
  quotaQuerySpec,
  useBackendGatedQuotaQuery,
} from "./quotaPolicy";
import { providersApi, type ProviderCardInfo } from "@/lib/api/providers";
import { usageApi } from "@/lib/api/usage";
import { sessionsApi } from "@/lib/api/sessions";
import type { AppId } from "@/lib/api/types";
import type { Provider, UsageResult, SessionMeta } from "@/types";
import type { QuotaFailureKind } from "@/types/subscription";
import { usageKeys } from "@/lib/query/usage";
import { extractErrorMessage } from "@/utils/errorUtils";
export { useSettingsQuery } from "./settings";

const sortProviders = (
  providers: Record<string, Provider>,
): Record<string, Provider> => {
  const sortedEntries = Object.values(providers)
    .sort((a, b) => {
      const indexA = a.sortIndex ?? Number.MAX_SAFE_INTEGER;
      const indexB = b.sortIndex ?? Number.MAX_SAFE_INTEGER;
      if (indexA !== indexB) {
        return indexA - indexB;
      }

      const timeA = a.createdAt ?? 0;
      const timeB = b.createdAt ?? 0;
      if (timeA === timeB) {
        return a.name.localeCompare(b.name, "zh-CN");
      }
      return timeA - timeB;
    })
    .map((provider) => [provider.id, provider] as const);

  return Object.fromEntries(sortedEntries);
};

export const CLAUDE_DESKTOP_STATUS_QUERY_KEY = ["claudeDesktopStatus"] as const;

export interface ProvidersQueryData {
  providers: Record<string, Provider>;
  currentProviderId: string;
  /**
   * 后端对每张卡的判断（身份、额度来源），和 `providers` 出自同一次读取：卡片渲染时两者
   * 总是同时可用，不会出现新卡配旧身份的一帧。
   */
  cards: Record<string, ProviderCardInfo>;
}

export interface UseProvidersQueryOptions {
  isProxyRunning?: boolean; // 代理服务是否运行中
}

/**
 * 供应商列表的查询键与读取函数。App 启动后用它把其他应用的列表预取进缓存，
 * 第一次切过去时直接有数据，不用先画骨架。
 */
export const providersQueryOptions = (appId: AppId) => ({
  queryKey: ["providers", appId] as const,
  // 列表很小：没人订阅时也一直留在缓存里，过了默认的 5 分钟再切过去也不画骨架
  gcTime: Infinity,
  // 不设 staleTime：Pi、Kimi、Copilot CLI 等应用的列表现读客户端自己的文件，终端里改完
  // 切回窗口要立刻重读。只想复用缓存的地方（如授权中心）在自己的订阅上加 staleTime。
  queryFn: async (): Promise<ProvidersQueryData> => {
    const providers: Record<string, Provider> = {};
    const cards: Record<string, ProviderCardInfo> = {};
    let currentProviderId = "";

    try {
      const entries = await providersApi.getCards(appId);
      for (const [id, { provider, ...card }] of Object.entries(entries)) {
        providers[id] = provider;
        cards[id] = card;
      }
    } catch (error) {
      console.error("获取供应商列表失败:", error);
    }

    try {
      currentProviderId = await providersApi.getCurrent(appId);
    } catch (error) {
      console.error("获取当前供应商失败:", error);
    }

    return {
      providers: sortProviders(providers),
      currentProviderId,
      cards,
    };
  },
});

export const useProvidersQuery = (
  appId: AppId,
  options?: UseProvidersQueryOptions,
): UseQueryResult<ProvidersQueryData> => {
  const { isProxyRunning = false } = options || {};

  // 不设 keepPreviousData：键只随应用变化，占位数据就是上一个应用的列表，
  // 切应用时会先闪一下别家的卡片
  return useQuery({
    ...providersQueryOptions(appId),
    // 当代理服务运行时，每 10 秒刷新一次供应商列表
    // 这样可以自动反映后端熔断器自动禁用代理目标的变更
    refetchInterval: isProxyRunning ? 10000 : false,
  });
};

export interface UseUsageQueryOptions {
  enabled?: boolean;
  autoQueryInterval?: number; // 自动查询间隔（分钟），0 表示禁用
}

/** keep-last-good 判定所需的最小结果形状（UsageResult / SubscriptionQuota 都满足）。 */
export interface UsageLikeResult {
  success: boolean;
  error?: string | null;
  /** 没查到的原因类别，由后端取数处给出 */
  failureKind?: QuotaFailureKind | null;
  /** 这份结果是什么时候向服务方查到的（ms）；脚本结果没有 */
  queriedAt?: number | null;
}

/** 最近一次成功的结果快照（keep-last-good 用）。 */
export interface LastGoodSnapshot<T> {
  data: T;
  at: number; // 该成功结果的获取时刻（ms）
}

/**
 * 在最近一次成功后多久内，失败仍继续展示该成功值。和后端额度仓库的 `KEEP_LAST_GOOD_MS` 是
 * 同一个窗口，两边的值经 `tests/config/backendConstants.json` 比对。
 */
export const KEEP_LAST_GOOD_MS = 10 * 60 * 1000; // 10 分钟

/**
 * 一次用量/额度查询失败是否属于"瞬时"（可被 keep-last-good 短暂掩盖）。类别由后端取数处
 * 给出（网络错误、超时、上游 5xx / 429），这里只读类别，不看报错文案。
 *
 * 仅瞬时失败才允许继续展示上一次成功；**确定性失败**（鉴权失败、空 API Key、未知供应商、
 * 4xx、脚本/解析错误等）必须立即透出——用户改/删凭据后要马上看到，否则会一直显示过期
 * 额度直到窗口结束。没带类别的失败一律按确定性处理，绝不误掩盖。
 *
 * 注：后端的额度命令只有瞬时的传输层失败（send 失败/超时/读体中断）以 Err 返回 →
 * invoke reject，到不了这里——那类失败由 [`resolveDisplayUsage`] 的 `rejected` 分支按同一
 * 窗口处理。取数以确定性的报错告终（没有账号、登录过期、配置错误）时后端返回的是带类别的
 * 失败结果，和别的确定性失败一样走这里。
 */
function isTransientFailure(result: UsageLikeResult): boolean {
  return !result.success && result.failureKind === "transient";
}

/**
 * Keep-last-good 的纯决策函数（无 ref、无时钟，`now` 注入以便测试）。
 * 对 `UsageResult`（脚本路径）与 `SubscriptionQuota`（订阅系 hooks）通用。
 *
 * 策略：当失败是**瞬时**（后端给的类别为 `transient`，即 5xx/429 等）且最近一次
 * 成功在 `keepMs` 内时，不抹掉它，继续展示该成功值，并把 `lastQueriedAt` 指向该
 * 成功的时刻（相对时间自然走到"10 分钟前"后过期翻红）；超出窗口、或从无成功记录
 * 时照常展示失败。
 *
 * **确定性失败**（鉴权/空 key/未知供应商/4xx 等）不仅立即透出，还会**清空 `lastGood`**：
 * 旧成功快照已不可信，否则随后一次网络抖动会把"配置/鉴权已失效"的旧额度重新复活。
 *
 * reject 只有一种：瞬时的传输层失败（网络/超时/读体中断，后端以 Err 返回；确定性的
 * 报错不 reject，以带类别的失败结果返回）。由 `rejected` 标志处理：react-query 保留的
 * 上次成功 `data` 是**陈旧**的，不能当新鲜成功无限期展示
 * ——同样只在 `keepMs` 窗口内（锚定上次真实成功时刻）继续展示，超窗后 `data`
 * 置空，由调用方合成失败占位透出。否则「彻底断网」反而比「单次 5xx」掩盖更久。
 */
export interface ResolveDisplayUsageOptions {
  /** 本次查询是否以 reject 告终（invoke Err；react-query 会保留上次成功 data）。 */
  rejected?: boolean;
  keepMs?: number;
}

/**
 * 一份成功结果真正查到的时刻：keep-last-good 的窗口锚在这里。
 *
 * 结果到达界面的时刻（`dataUpdatedAt`）不一定是它查到的时刻：后端在失败复用窗口里不重查，
 * 会把仓库里上一次成功的结果原样再给一遍（`queriedAt` 还是当时的）。按到达时刻算的话，每
 * 来一次这样的结果窗口就往后挪一次，旧数字能在后端的窗口过了之后再多留一个窗口。结果自己
 * 带着查到的时刻就用它；没带的（脚本结果）仍按到达时刻。
 */
function succeededAt(
  raw: UsageLikeResult,
  dataUpdatedAt: number,
  now: number,
): number {
  const arrivedAt = dataUpdatedAt || now;
  const { queriedAt } = raw;
  return typeof queriedAt === "number" && queriedAt > 0
    ? Math.min(queriedAt, arrivedAt)
    : arrivedAt;
}

export function resolveDisplayUsage<T extends UsageLikeResult>(
  raw: T | undefined,
  dataUpdatedAt: number,
  prevLastGood: LastGoodSnapshot<T> | null,
  now: number,
  options: ResolveDisplayUsageOptions = {},
): {
  data: T | undefined;
  lastQueriedAt: number | null;
  lastGood: LastGoodSnapshot<T> | null;
} {
  const { rejected = false, keepMs = KEEP_LAST_GOOD_MS } = options;

  if (rejected && raw?.success) {
    // reject 时看到的"成功"是 react-query 保留的旧值。用它补种 lastGood——锚定
    // 上次真实成功时刻（结果自带的 queriedAt，没有就用 dataUpdatedAt），且从 query 缓存派生，组件重挂丢失 ref
    // 后窗口判定依然成立。
    const lastGood = { data: raw, at: succeededAt(raw, dataUpdatedAt, now) };
    if (now - lastGood.at < keepMs) {
      return { data: raw, lastQueriedAt: lastGood.at, lastGood };
    }
    // 超窗：陈旧成功不再展示（调用方合成失败占位）。快照保留而非清空——reject
    // 属瞬时、不代表旧值失信（与 5xx 的"不清空"一致）；窗口锚定成功时刻，
    // 超窗后自然保持失效，直到下次成功刷新。
    return { data: undefined, lastQueriedAt: lastGood.at, lastGood };
  }

  let lastGood = prevLastGood;
  if (raw?.success) {
    // 成功：刷新快照（锚在它真正查到的时刻，见 succeededAt）
    lastGood = { data: raw, at: succeededAt(raw, dataUpdatedAt, now) };
  } else if (raw && !isTransientFailure(raw)) {
    // 确定性失败（鉴权/空 key/未知供应商/4xx 等）：旧成功快照已不可信，丢弃它，
    // 避免后续一次网络抖动把"配置/鉴权已失效"的旧额度重新复活。
    lastGood = null;
  }

  let data = raw;
  let lastQueriedAt = dataUpdatedAt || null;
  if (
    raw &&
    !raw.success &&
    isTransientFailure(raw) && // 仅瞬时/网络类失败才掩盖；确定性失败立即透出
    lastGood &&
    now - lastGood.at < keepMs
  ) {
    data = lastGood.data;
    lastQueriedAt = lastGood.at;
  }

  return { data, lastQueriedAt, lastGood };
}

/** 一张卡按用量配置查的脚本额度是哪条查询。 */
export const scriptUsageQuery = (providerId: string, appId: AppId) =>
  quotaQuerySpec<UsageResult | null>({
    queryKey: usageKeys.script(providerId, appId),
    queryFn: (trigger) => usageApi.query(providerId, appId, trigger),
  });

export const useUsageQuery = (
  providerId: string,
  appId: AppId,
  options?: UseUsageQueryOptions,
) => {
  const { enabled = true, autoQueryInterval = 0 } = options || {};

  // 计算 staleTime：有自动刷新间隔就和它一致；没有（不定时重查）时用通用的时效。
  // 这样可以避免切换 app 页面时重复触发查询
  const staleTime =
    autoQueryInterval > 0
      ? autoQueryInterval * 60 * 1000 // 与刷新间隔保持一致
      : QUOTA_STALE_AFTER_MS;

  // 这条查询不被前端的「只手动查询额度」拦：第三方余额 / 脚本不受它约束。卡上存着官方
  // 模板时由后端按 trigger 决定取不取数；被拦下又没有快照时返回 null（还没查过）。
  const query = useBackendGatedQuotaQuery<UsageResult | null>({
    ...scriptUsageQuery(providerId, appId),
    enabled: enabled && !!providerId,
    refetchInterval:
      autoQueryInterval > 0
        ? Math.max(autoQueryInterval, 1) * 60 * 1000 // 最小1分钟
        : false,
    refetchIntervalInBackground: true, // 后台也继续定时查询
    refetchOnWindowFocus: false,
    // 用量查询面向跨境/第三方端点，单次网络抖动或瞬时 5xx 不应直接判失败。
    // 后端只把瞬时传输失败（网络/超时/读体中断）以 Err 返回 → invoke reject，
    // retry 在此真正生效；reject 保留的旧 data 与 Ok(success:false) 的 5xx/429
    // 一样，只在 resolveDisplayUsage 的 keep-last-good 窗口内继续展示。
    retry: 1,
    retryDelay: 1500,
    staleTime, // 使用动态计算的缓存时间
    gcTime: 10 * 60 * 1000, // 缓存保留 10 分钟（组件卸载后）
  });

  // Keep-last-good：失败时在 10 分钟窗口内继续展示上一次成功值（见 resolveDisplayUsage）。
  // 每个 hook 实例各持一份 ref（按卡片维度）；ref 写入是幂等的（同份成功重复写无副作用）。
  const lastGoodRef = useRef<LastGoodSnapshot<UsageResult> | null>(null);
  const { data, lastQueriedAt, lastGood } = resolveDisplayUsage(
    query.data ?? undefined,
    query.dataUpdatedAt,
    lastGoodRef.current,
    Date.now(),
    { rejected: query.isError },
  );
  lastGoodRef.current = lastGood;

  return {
    ...query,
    // reject 且无可展示值（首次查询即失败，或保留的旧成功已超窗）：合成失败占位，
    // 让 footer/卡片渲染失败态 + 重试入口，并透出 reject 的错误文案。
    data:
      data ??
      (query.isError
        ? {
            success: false,
            error: extractErrorMessage(query.error) || undefined,
          }
        : undefined),
    lastQueriedAt,
    // 只手动查询额度、这张卡查的是官方账号接口、还没查过：界面放一句「点刷新查询额度」
    // （首次手动加载期间也保留，让刷新图标继续转圈）
    manualIdle: query.data === null && !query.isError,
  };
};

export const useSessionsQuery = () => {
  return useQuery<SessionMeta[]>({
    queryKey: ["sessions"],
    queryFn: async () => sessionsApi.list(),
    staleTime: 30 * 1000,
  });
};

// 会话消息查询已迁到 ./sessions（阅读页数据层），这里保留转发给旧调用方
