import { useTranslation } from "react-i18next";
import { QuotaFooterView } from "@/components/quota/QuotaFooter";
import type { QuotaDisplay } from "@/components/quota/quotaRules";
import { subscriptionQuotaView } from "@/components/quota/quotaViews";
import type { SubscriptionQuota } from "@/types/subscription";

interface SubscriptionQuotaViewProps {
  quota: SubscriptionQuota | undefined;
  loading: boolean;
  refetch: () => unknown;
  /** 登录过期提示里的 CLI 命令名；不传＝账号由 CC Switch 自管 */
  appIdForExpiredHint?: string;
  inline?: boolean;
  display?: QuotaDisplay;
  emptyText?: string;
  /** 只手动查询、还没查过（hook 的 manualIdle） */
  idle?: boolean;
}

/**
 * 一份 SubscriptionQuota 在通用额度区里的样子：登记表里订阅额度的条目都是
 * `subscriptionQuotaView` 转行 + `QuotaFooterView` 画，这里照同样的接法接起来。
 */
export function SubscriptionQuotaView({
  quota,
  loading,
  refetch,
  appIdForExpiredHint,
  inline = false,
  display = "left",
  emptyText,
  idle = false,
}: SubscriptionQuotaViewProps) {
  const { t, i18n } = useTranslation();
  const view = quota
    ? subscriptionQuotaView(
        {
          t,
          locale: i18n.language,
          display,
          surface: inline ? "card" : "expanded",
        },
        quota,
        { expiredHintTool: appIdForExpiredHint, emptyText },
      )
    : null;
  return (
    <QuotaFooterView
      view={view}
      queriedAt={quota?.queriedAt}
      loading={loading}
      refetch={refetch}
      idle={!quota && idle}
      inline={inline}
    />
  );
}
