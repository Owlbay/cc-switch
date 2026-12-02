import type { SubscriptionQuota } from "@/types/subscription";
import type { CodebuddyQuota, WorkBuddyQuota } from "@/lib/api/auth";
import type { CopilotQuota } from "@/lib/query/copilot";
import {
  creditExpiryLine,
  formatCredits,
  workbuddyAccountView,
  workbuddyCardLines,
} from "@/components/providers/workbuddyQuota";
import { copilotQuotaRows } from "./copilotQuotaLines";
import { toneForLeft } from "./quotaRules";
import {
  quotaFailureReason,
  quotaRows,
  tierBreakdown,
} from "./subscriptionQuotaLines";
import type { QuotaView, QuotaViewContext } from "./quotaView";

/**
 * 各种额度数据 → {@link QuotaView} 的转行函数。能归一成 SubscriptionQuota 的服务共用
 * {@link subscriptionQuotaView}；数据结构特殊的各有一个。
 */

interface SubscriptionViewOptions {
  /**
   * 展开时登录过期提示里的 CLI 命令名（`subscription.expiredHint` 的 {tool}）。
   * 不传＝账号由 CC Switch 自管（Codex / xAI OAuth），没有 CLI 命令可跑，提示改为去授权中心重新登录
   */
  expiredHintTool?: string;
  /** 查询成功但一档都没有时写的一句（Kimi 没订阅的号返回空对象）；不给时不显示 */
  emptyText?: string;
}

/**
 * SubscriptionQuota → 要画的东西：not_found / parse_error 不显示；登录过期 / 令牌待刷新 /
 * 查询失败写「额度查询失败」+ 原因；成功按档写剩余或已用。卡片上按组合并档位并附下拉，
 * 展开时逐档列出并附「额外用量」。
 */
export function subscriptionQuotaView(
  { t, locale, display, surface }: QuotaViewContext,
  quota: SubscriptionQuota,
  { expiredHintTool, emptyText }: SubscriptionViewOptions = {},
): QuotaView {
  // 无凭据 / 凭据解析错误 → 不显示（静默）
  if (
    quota.credentialStatus === "not_found" ||
    quota.credentialStatus === "parse_error"
  ) {
    return null;
  }

  if (!quota.success) {
    // 登录过期和令牌待刷新都是重新登录一次就能解决，展开时给同一条提示
    const expired =
      quota.credentialStatus === "expired" ||
      quota.credentialStatus === "refresh_pending";
    return {
      kind: "failed",
      reason: quotaFailureReason(t, quota),
      expandedReason: expired
        ? expiredHintTool
          ? t("subscription.expiredHint", { tool: expiredHintTool })
          : t("subscription.expiredHintAccounts")
        : undefined,
    };
  }

  const inline = surface === "card";
  const rows = quotaRows(t, quota, locale, { inline, display });
  if (rows.length === 0) {
    return emptyText ? { kind: "note", text: emptyText } : null;
  }

  const extra = quota.extraUsage;
  return {
    kind: "rows",
    rows,
    breakdown: inline
      ? (tierBreakdown(t, quota.tiers || [], display) ?? undefined)
      : undefined,
    footer:
      surface === "expanded" && extra?.isEnabled ? (
        <div className="mt-2 border-t border-border pt-2 text-caption text-fg-2">
          <span className="font-medium">{t("subscription.extraUsage")}: </span>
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
      ) : undefined,
  };
}

/**
 * GitHub Copilot 的三项额度（高级请求、补全、聊天，各带重置时间）。卡片上位置紧，计划不含的项
 * 不占一行；授权中心的账号行照列，套餐已在账号第二行，悬停说明里不重复。
 */
export function copilotQuotaView(
  { t, locale, display, surface }: QuotaViewContext,
  quota: CopilotQuota,
): QuotaView {
  if (!quota.success) {
    return surface === "expanded"
      ? null
      : {
          kind: "failed",
          reason: quota.error || t("subscription.queryFailed"),
        };
  }
  const tiers =
    surface === "card"
      ? quota.tiers.filter((tier) => tier.included)
      : quota.tiers;
  if (tiers.length === 0) return null;
  return {
    kind: "rows",
    rows: copilotQuotaRows(t, tiers, {
      display,
      locale,
      plan: surface === "account" ? undefined : quota.plan,
    }),
    title: quota.plan || undefined,
  };
}

/**
 * CodeBuddy 的套餐积分：一行「套餐名  额度条  剩余积分」，悬停写全总量 / 剩余 / 已用；有会到期的
 * 积分时第二行写最早到期的那笔。卡片上没有档名一列，套餐名并进文字（到期那行不带标签）；
 * 授权中心的账号行第二行已显示套餐，标签只写「积分 / 企业版」。
 */
export function codebuddyQuotaView(
  { t, locale, display, surface }: QuotaViewContext,
  quota: CodebuddyQuota,
): QuotaView {
  if (
    quota.credentialStatus === "not_found" ||
    quota.credentialStatus === "parse_error"
  ) {
    return null;
  }
  if (!quota.success) {
    const reason =
      quota.credentialStatus === "expired"
        ? t("quota.reason.loginExpired")
        : quota.credentialStatus === "refresh_pending"
          ? t("authCenter.codebuddy.quota.refreshPending", {
              defaultValue: "令牌待 CodeBuddy 续期，切到这个号用一次后再查",
            })
          : quota.error || t("subscription.queryFailed");
    return { kind: "failed", reason };
  }

  const onCard = surface === "card";
  const label =
    (surface === "account" ? null : quota.planName) ||
    (quota.enterprise
      ? t("authCenter.codebuddy.quota.enterprise", { defaultValue: "企业版" })
      : t("authCenter.codebuddy.quota.credits", { defaultValue: "积分" }));
  const withLabel = (text: string) => (onCard ? `${label} ${text}` : text);
  const remaining = formatCredits(quota.remaining, locale);
  const used = formatCredits(quota.used, locale);
  const total = formatCredits(quota.total, locale);

  if (quota.unlimited) {
    const caption = t("authCenter.codebuddy.quota.unlimited", {
      defaultValue: "不限量",
    });
    return {
      kind: "rows",
      rows: [
        {
          label,
          line: {
            key: "codebuddy_credits",
            left: Infinity,
            tone: "normal",
            text: withLabel(caption),
            caption,
            value: used,
            detail: t("authCenter.codebuddy.quota.usedDetail", {
              defaultValue: "本周期已用 {{used}} 积分",
              used,
            }),
          },
        },
      ],
    };
  }

  const leftPct =
    quota.total > 0
      ? Math.max(0, Math.min(100, (quota.remaining / quota.total) * 100))
      : 0;
  const showUsed = display === "used";
  const value =
    quota.remaining <= 0 ? t("quota.usedUp") : showUsed ? used : remaining;
  // 和 WorkBuddy 一样：最早到期的积分另起一行（同一套计费后端）
  const expiry = creditExpiryLine(
    t,
    quota.expiries,
    locale,
    "codebuddy_expiry",
  );
  return {
    kind: "rows",
    rows: [
      {
        label,
        line: {
          key: "codebuddy_credits",
          left: leftPct,
          bar: showUsed ? 100 - leftPct : leftPct,
          tone: toneForLeft(quota.remaining <= 0 ? 0 : leftPct),
          text: withLabel(value),
          value,
          detail: t("authCenter.codebuddy.quota.detail", {
            defaultValue:
              "积分剩余 {{remaining}} / 共 {{total}}，已用 {{used}}",
            remaining,
            total,
            used,
          }),
        },
      },
      ...(expiry ? [{ label: t("workbuddy.quota.expiry"), line: expiry }] : []),
    ],
  };
}

/**
 * WorkBuddy 的套餐积分。卡片上：积分一行，第二行写最早到期的积分或「xx 更新」（显示的是上次
 * 结果时）；授权中心：积分一行加到期一行。不限量的企业号只写已用。
 */
export function workbuddyQuotaView(
  { t, locale, display, surface, planInLabel = true }: QuotaViewContext,
  quota: WorkBuddyQuota,
): QuotaView {
  if (surface !== "card") {
    return workbuddyAccountView(t, quota, locale, display, planInLabel);
  }
  const lines = workbuddyCardLines(t, quota, locale, display);
  return lines
    ? { kind: "rows", rows: lines.map((line) => ({ label: "", line })) }
    : null;
}
