import type { TFunction } from "i18next";
import type { CopilotQuotaKind, CopilotQuotaTier } from "@/lib/query/copilot";
import {
  tierLine,
  type QuotaDisplay,
  type QuotaLine,
} from "@/components/quota/quotaRules";

const COPILOT_TIER_LABEL_KEYS: Record<CopilotQuotaKind, string> = {
  premium: "subscription.copilotPremium",
  completions: "subscription.copilotCompletions",
  chat: "subscription.copilotChat",
};

/**
 * Copilot 各项额度 → 额度行。只画百分比的话，Max 和 Free 月初都是「剩余 100%」，
 * 所以把「剩余 x / 共 y」写进悬停说明；plan 给了就排在前面。计划不含的项写「不含」。
 */
export function copilotQuotaRows(
  t: TFunction,
  tiers: CopilotQuotaTier[],
  {
    display,
    locale,
    plan,
  }: { display: QuotaDisplay; locale: string; plan?: string | null },
): { label: string; line: QuotaLine }[] {
  const fmt = (n: number) => n.toLocaleString(locale);
  return tiers.map((tier) => {
    const label = t(COPILOT_TIER_LABEL_KEYS[tier.name]);
    if (!tier.included) {
      // 额度条的位置写一句灰字，数值格空着
      const caption = t("subscription.copilotNotIncluded");
      return {
        label,
        line: {
          key: tier.name,
          text: caption,
          caption,
          value: "",
          tone: "normal",
          left: 100,
          label,
          detail: plan || undefined,
        },
      };
    }
    const count = t("subscription.copilotCount", {
      remaining: fmt(tier.remaining),
      total: fmt(tier.entitlement),
    });
    return {
      label,
      line: {
        ...tierLine(t, tier, label, { display }),
        detail: [plan, count].filter(Boolean).join(" · "),
      },
    };
  });
}
