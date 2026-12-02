import type { TFunction } from "i18next";
import type { QuotaTier, SubscriptionQuota } from "@/types/subscription";
import {
  creditsBreakdownItem,
  creditsLine,
  resetCreditsLine,
  resetText,
  tierLine,
  type QuotaBreakdown,
  type QuotaDisplay,
  type QuotaLine,
} from "@/components/quota/quotaRules";

/**
 * 订阅额度（SubscriptionQuota）→ 额度行的纯转换：档名映射、卡片上的分组合并、失败原因。
 * 不含渲染；卡片额度区和授权中心的账号额度列都经 `subscriptionQuotaView` 用它。
 */
/** 已知 tier 名称的显示映射（官方订阅 + Token Plan 共用） */
export const TIER_I18N_KEYS: Record<string, string> = {
  five_hour: "subscription.fiveHour",
  seven_day: "subscription.sevenDay",
  seven_day_fable: "subscription.sevenDayFable",
  seven_day_opus: "subscription.sevenDayOpus",
  seven_day_sonnet: "subscription.sevenDaySonnet",
  // Codex 免费方案的次要窗口是 30 天（付费方案为 7 天）
  "30_day": "subscription.thirtyDay",
  // Gemini 模型分类
  gemini_pro: "subscription.geminiPro",
  gemini_flash: "subscription.geminiFlash",
  gemini_flash_lite: "subscription.geminiFlashLite",
  // Antigravity：Gemini 一组、Claude 和 GPT 一组，各有 5 小时和每周两档；Pro 档另有 Argon 每周
  agy_gemini_five_hour: "subscription.agyGeminiFiveHour",
  agy_gemini_weekly: "subscription.agyGeminiWeekly",
  agy_gemini_argon_weekly: "subscription.agyGeminiArgonWeekly",
  agy_third_party_five_hour: "subscription.agyThirdPartyFiveHour",
  agy_third_party_weekly: "subscription.agyThirdPartyWeekly",
  // Token Plan（five_hour 已在上方官方映射中）
  weekly_limit: "subscription.sevenDay",
  // 火山方舟 Agent Plan / Coding Plan 的月窗口
  monthly: "subscription.monthly",
  kimi_monthly_total: "subscription.kimiMonthlyTotal",
  kimi_monthly_code: "subscription.kimiMonthlyCode",
  // Grok credit 额度的兜底窗口（重置距离可识别时归入 weekly_limit/monthly）
  credits: "subscription.credits",
  // GitHub Copilot
  premium: "subscription.copilotPremium",
};

/** 卡片上不显示的档（展开时仍列出） */
const HIDDEN_INLINE_TIERS = new Set(["seven_day_sonnet"]);

/**
 * 卡片上按组只留剩余最少的一档、标签写组名（展开时仍逐档列出）：
 * Antigravity 的 Gemini、Claude 和 GPT 两组各有 5 小时和每周两档（Pro 档 Gemini 组另有 Argon 每周），
 * 四五档在卡片上放不下。Argon 也算进 Gemini 组，卡片始终两行、位置不随用量跳。
 * Kimi 的两个月额度池同样只显示剩余最少的一档，明细保留各自的值。
 */
const INLINE_TIER_GROUPS: Record<string, string> = {
  agy_gemini_five_hour: "subscription.agyGemini",
  agy_gemini_weekly: "subscription.agyGemini",
  agy_gemini_argon_weekly: "subscription.agyGemini",
  agy_third_party_five_hour: "subscription.agyThirdParty",
  agy_third_party_weekly: "subscription.agyThirdParty",
  kimi_monthly_total: "subscription.monthly",
  kimi_monthly_code: "subscription.monthly",
};

export function collapseInlineGroups(tiers: QuotaTier[]): QuotaTier[] {
  const kept = new Map<string, QuotaTier>();
  for (const tier of tiers) {
    const group = INLINE_TIER_GROUPS[tier.name] ?? tier.name;
    const current = kept.get(group);
    if (!current || tier.utilization > current.utilization) {
      kept.set(group, tier);
    }
  }
  return tiers.filter((tier) =>
    [...kept.values()].some((keptTier) => keptTier === tier),
  );
}

/**
 * 卡片按组合并过档位时（Antigravity），整列做成一个下拉逐档列出：
 * 「Gemini 5 小时  4h59m后重置  剩余 100%」。没合并时不需要（null）
 */
export function tierBreakdown(
  t: TFunction,
  tiers: QuotaTier[],
  display: QuotaDisplay = "left",
): QuotaBreakdown | null {
  const known = tiers.filter((tier) => tier.name in TIER_I18N_KEYS);
  if (collapseInlineGroups(known).length === known.length) return null;
  return {
    title: t("quota.windows.title"),
    openLabel: t("quota.windows.showAll"),
    items: known.map((tier) => {
      const label = tierLabel(t, tier.name);
      const line = tierLine(t, tier, label, { display });
      return {
        key: tier.name,
        label,
        hint: resetText(t, line) ?? undefined,
        value: line.value ?? line.text,
        tone: line.tone,
      };
    }),
  };
}

export function tierLabel(t: TFunction, name: string, inline = false): string {
  const key = (inline && INLINE_TIER_GROUPS[name]) || TIER_I18N_KEYS[name];
  return key ? t(key) : name;
}

/** 卡片合并行里的短档名（`subscription.short.*`，英日用缩写） */
export function tierShortLabel(
  t: TFunction,
  name: string,
  inline = false,
): string {
  if (inline && INLINE_TIER_GROUPS[name]) return t(INLINE_TIER_GROUPS[name]);
  const key = TIER_I18N_KEYS[name];
  return key ? t(key.replace("subscription.", "subscription.short.")) : name;
}

/** 已知档位 → 额度行 */
export function tierLines(
  t: TFunction,
  tiers: QuotaTier[],
  {
    inline = false,
    display = "left",
  }: { inline?: boolean; display?: QuotaDisplay } = {},
): { label: string; line: QuotaLine }[] {
  const known = tiers
    .filter((tier) => tier.name in TIER_I18N_KEYS)
    .filter((tier) => !inline || !HIDDEN_INLINE_TIERS.has(tier.name));
  return (inline ? collapseInlineGroups(known) : known).map((tier) => {
    const group = inline ? INLINE_TIER_GROUPS[tier.name] : undefined;
    const label = group ? t(group) : tierLabel(t, tier.name);
    return {
      label,
      line: tierLine(t, tier, label, {
        short: group ? label : tierShortLabel(t, tier.name),
        display,
      }),
    };
  });
}

/**
 * 一份查询成功的订阅额度要画的行：各档，再加存下的重置次数和 Credits 余额（只有 ChatGPT 订阅有）。
 * Credits 要等额度用完才扣，卡片上平时不占位置（点开重置次数能看到），有一档用完才露出来，并排在重置次数前面：
 * 卡片合并行放不下时按剩余挑段，两者都没有比例、谁在前留谁（见 pickLines）
 */
export function quotaRows(
  t: TFunction,
  quota: SubscriptionQuota,
  locale: string,
  {
    inline = false,
    display = "left",
  }: { inline?: boolean; display?: QuotaDisplay } = {},
): { label: string; line: QuotaLine }[] {
  const rows = tierLines(t, quota.tiers || [], { inline, display });
  // 一档都没有时额度整块不显示，重置次数、余额也不单独出来
  if (rows.length === 0) return rows;
  const balance = creditsLine(t, quota.creditsBalance, { locale });
  // 卡片上点开重置次数时附带余额（展开时余额自己有一行，不重复）
  const resets = resetCreditsLine(t, quota.resetCredits, {
    locale,
    footer: inline && balance ? [creditsBreakdownItem(t, balance)] : undefined,
  });
  const credits =
    inline && !rows.some((row) => row.line.left <= 0) ? null : balance;
  const resetsRow = resets && {
    label: t("quota.resetCredits.label"),
    line: resets,
  };
  const creditsRow = credits && {
    label: t("quota.credits.label"),
    line: credits,
  };
  const extras = inline ? [creditsRow, resetsRow] : [resetsRow, creditsRow];
  return [
    ...rows,
    ...extras.filter((row): row is NonNullable<typeof row> => Boolean(row)),
  ];
}

/** 额度查询失败的原因：登录过期 / 令牌待刷新写固定文案，其余写后端给的错误 */
export function quotaFailureReason(
  t: TFunction,
  quota: SubscriptionQuota,
): string {
  if (quota.credentialStatus === "expired") {
    return t("quota.reason.loginExpired");
  }
  if (quota.credentialStatus === "refresh_pending") {
    return t("quota.reason.tokenRefreshPending");
  }
  return quota.error || t("subscription.queryFailed");
}
