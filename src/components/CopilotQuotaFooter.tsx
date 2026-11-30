import React from "react";
import { useTranslation } from "react-i18next";
import type { ProviderMeta } from "@/types";
import { useCopilotQuota } from "@/lib/query/copilot";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { PROVIDER_TYPES } from "@/config/constants";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import { ManualQuotaIdle } from "@/components/SubscriptionQuotaFooter";
import { failedLines } from "@/components/quota/quotaRules";
import { copilotQuotaRows } from "@/components/quota/copilotQuotaLines";

interface CopilotQuotaFooterProps {
  meta?: ProviderMeta;
  inline?: boolean;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  /** 指定查询的账号，覆盖 meta 里绑定的账号（Copilot CLI 官方卡跟着 CLI 当前登录） */
  accountId?: string | null;
}

const CopilotQuotaFooter: React.FC<CopilotQuotaFooterProps> = ({
  meta,
  inline = false,
  isCurrent = false,
  accountId: accountIdOverride,
}) => {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const accountId =
    accountIdOverride !== undefined
      ? accountIdOverride
      : resolveManagedAccountId(meta, PROVIDER_TYPES.GITHUB_COPILOT);

  const {
    data: quota,
    isFetching: loading,
    refetch,
    manualIdle,
  } = useCopilotQuota(accountId, { enabled: true, autoQuery: isCurrent });

  if (!quota) {
    return manualIdle ? (
      <ManualQuotaIdle inline={inline} loading={loading} refetch={refetch} />
    ) : null;
  }

  if (!quota.success) {
    return inline ? (
      <QuotaLines
        lines={failedLines(t, quota.error || t("subscription.queryFailed"))}
        queriedAt={quota.queriedAt}
        loading={loading}
        onRefresh={refetch}
      />
    ) : null;
  }

  // 卡片上位置紧，计划不含的项不占一行；授权中心的账号行照列
  const tiers = inline
    ? quota.tiers.filter((tier) => tier.included)
    : quota.tiers;
  if (tiers.length === 0) return null;
  const rows = copilotQuotaRows(t, tiers, {
    display,
    locale: i18n.language,
    plan: quota.plan,
  });

  if (inline) {
    return (
      <QuotaLines
        lines={rows.map((row) => row.line)}
        queriedAt={quota.queriedAt}
        loading={loading}
        onRefresh={refetch}
      />
    );
  }

  return (
    <QuotaBars
      className="mt-3"
      title={quota.plan || t("subscription.title")}
      rows={rows}
      queriedAt={quota.queriedAt}
      loading={loading}
      onRefresh={refetch}
    />
  );
};

export default CopilotQuotaFooter;
