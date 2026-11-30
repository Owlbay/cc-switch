import React from "react";
import { useTranslation } from "react-i18next";
import type { AppId } from "@/lib/api";
import { useSubscriptionQuota } from "@/lib/query/subscription";
import type { SubscriptionQuota } from "@/types/subscription";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { failedLines, type QuotaDisplay } from "@/components/quota/quotaRules";
import {
  quotaFailureReason,
  quotaRows,
  tierBreakdown,
} from "@/components/quota/subscriptionQuotaLines";

interface SubscriptionQuotaFooterProps {
  appId: AppId;
  inline?: boolean;
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

interface SubscriptionQuotaViewProps {
  quota: SubscriptionQuota | undefined;
  loading: boolean;
  /** 原样传 refetch：额度列靠它返回的结果判断点击重查的成败 */
  refetch: () => unknown;
  /**
   * 用于 `subscription.expiredHint` 的 {tool} 插值（CLI 命令名）；解耦了 hook 的 appId。
   * 不传＝账号由 CC Switch 自管（Codex / xAI OAuth），没有 CLI 命令可跑，提示改为去授权中心重新登录
   */
  appIdForExpiredHint?: string;
  inline?: boolean;
  /** 按档写剩余还是已用；由外层按设置传入，这里不读设置（见 useQuotaDisplay） */
  display?: QuotaDisplay;
  /** 查询成功但一档都没有时写的一句（Kimi 没订阅的号返回空对象）；不给时不显示 */
  emptyText?: string;
  /** 只手动查询、还没查过（hook 的 manualIdle）：写「点刷新查询额度」 */
  idle?: boolean;
}

/** 「额度只在手动刷新时查询」开着、还没查过时的占位：一句灰字 + 刷新 */
export function ManualQuotaIdle({
  inline,
  loading = false,
  refetch,
}: {
  inline: boolean;
  loading?: boolean;
  refetch: () => unknown;
}) {
  const { t } = useTranslation();
  const text = t("quota.manualIdle");
  if (inline) {
    return (
      <QuotaLines
        lines={[{ key: "idle", left: Infinity, tone: "muted", text }]}
        queriedAt={null}
        loading={loading}
        onRefresh={refetch}
      />
    );
  }
  return (
    <QuotaBars
      className="mt-3"
      title={t("subscription.title")}
      rows={[]}
      loading={loading}
      onRefresh={refetch}
      footer={<p className="text-caption text-fg-3">{text}</p>}
    />
  );
}

/**
 * 纯展示组件：渲染 SubscriptionQuota 的状态（not_found / parse_error 不显示；
 * 登录过期 / 令牌待刷新 / 查询失败写「额度查询失败」+ 原因；成功按档写剩余或已用），支持卡片（inline）和展开两种布局。
 *
 * 数据源由调用方 hook 注入，方便不同的额度后端复用同一套渲染逻辑：
 * - `SubscriptionQuotaFooter`（CLI 凭据路径，by appId）
 * - `CodexOauthQuotaFooter`（cc-switch 自管 OAuth 路径，by ChatGPT account）
 */
export const SubscriptionQuotaView: React.FC<SubscriptionQuotaViewProps> = ({
  quota,
  loading,
  refetch,
  appIdForExpiredHint,
  inline = false,
  display = "left",
  emptyText,
  idle = false,
}) => {
  const { t, i18n } = useTranslation();

  // 只手动查询、还没查过：写一句提示，点刷新再查（首次手动加载期间也保留占位让图标转圈）
  if (!quota && idle) {
    return (
      <ManualQuotaIdle inline={inline} loading={loading} refetch={refetch} />
    );
  }

  // 无凭据 / 凭据解析错误 → 不显示（静默）
  if (!quota || quota.credentialStatus === "not_found") return null;
  if (quota.credentialStatus === "parse_error") return null;

  if (!quota.success) {
    // 登录过期和令牌待刷新都是重新登录一次就能解决，展开时给同一条提示
    const expired =
      quota.credentialStatus === "expired" ||
      quota.credentialStatus === "refresh_pending";
    const reason = quotaFailureReason(t, quota);
    const lines = failedLines(t, reason);
    if (inline) {
      return (
        <QuotaLines
          lines={lines}
          queriedAt={quota.queriedAt}
          loading={loading}
          onRefresh={refetch}
        />
      );
    }
    return (
      <QuotaBars
        className="mt-3"
        title={t("subscription.title")}
        rows={[]}
        loading={loading}
        onRefresh={refetch}
        footer={
          <p className="text-caption">
            <span className="font-medium text-danger-text">
              {t("quota.failed")}
            </span>{" "}
            <span className="text-fg-3">
              {expired
                ? appIdForExpiredHint
                  ? t("subscription.expiredHint", { tool: appIdForExpiredHint })
                  : t("subscription.expiredHintAccounts")
                : reason}
            </span>
          </p>
        }
      />
    );
  }

  const rows = quotaRows(t, quota, i18n.language, { inline, display });
  if (rows.length === 0) {
    if (!emptyText) return null;
    if (inline) {
      return (
        <QuotaLines
          lines={[
            { key: "empty", left: Infinity, tone: "muted", text: emptyText },
          ]}
          queriedAt={quota.queriedAt}
          loading={loading}
          onRefresh={refetch}
        />
      );
    }
    return (
      <QuotaBars
        className="mt-3"
        title={t("subscription.title")}
        rows={[]}
        queriedAt={quota.queriedAt}
        loading={loading}
        onRefresh={refetch}
        footer={<p className="text-caption text-fg-3">{emptyText}</p>}
      />
    );
  }

  if (inline) {
    return (
      <QuotaLines
        lines={rows.map((row) => row.line)}
        queriedAt={quota.queriedAt}
        loading={loading}
        onRefresh={refetch}
        breakdown={tierBreakdown(t, quota.tiers || [], display) ?? undefined}
      />
    );
  }

  const extra = quota.extraUsage;
  return (
    <QuotaBars
      className="mt-3"
      title={t("subscription.title", { defaultValue: "Subscription Quota" })}
      rows={rows}
      queriedAt={quota.queriedAt}
      loading={loading}
      onRefresh={refetch}
      footer={
        extra?.isEnabled ? (
          <div className="mt-2 border-t border-border pt-2 text-caption text-fg-2">
            <span className="font-medium">
              {t("subscription.extraUsage")}:{" "}
            </span>
            <span className="tabular-nums">
              {extra.currency === "USD" ? "$" : ""}
              {(extra.usedCredits ?? 0).toFixed(2)}
              {extra.monthlyLimit != null && (
                <>
                  {" "}
                  / {extra.currency === "USD" ? "$" : ""}
                  {extra.monthlyLimit.toFixed(2)}
                </>
              )}
            </span>
          </div>
        ) : null
      }
    />
  );
};

/**
 * CLI 凭据路径下的薄 wrapper：通过 useSubscriptionQuota(appId) 自取数据
 * 后转发到 SubscriptionQuotaView。
 */
const SubscriptionQuotaFooter: React.FC<SubscriptionQuotaFooterProps> = ({
  appId,
  inline = false,
  isCurrent = false,
  autoQueryInterval = 5,
}) => {
  const display = useQuotaDisplay();
  const {
    data: quota,
    isFetching: loading,
    refetch,
    manualIdle,
  } = useSubscriptionQuota(
    appId,
    isCurrent,
    isCurrent && autoQueryInterval > 0,
    autoQueryInterval,
  );

  if (!isCurrent) return null;

  return (
    <SubscriptionQuotaView
      quota={quota}
      loading={loading}
      refetch={refetch}
      idle={manualIdle}
      // expiredHint 里的 {tool} 是 CLI 命令名：Grok 的命令是 `grok` 而非 appId
      appIdForExpiredHint={appId === "grokbuild" ? "grok" : appId}
      inline={inline}
      display={display}
    />
  );
};

export default SubscriptionQuotaFooter;
