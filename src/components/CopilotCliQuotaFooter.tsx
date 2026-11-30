import React, { type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { ProviderMeta } from "@/types";
import { QuotaFooterView } from "@/components/quota/QuotaFooter";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { useCopilotCliSignedInAccount } from "@/lib/query/copilot";

interface CopilotCliQuotaFooterProps {
  meta?: ProviderMeta;
  /** 账号定下来后，按 Copilot 账号画通用额度区（登记表传进来） */
  renderAccount: (accountId: string) => ReactNode;
}

/**
 * GitHub Copilot CLI 官方卡的 Premium 额度：绑了授权中心账号就查那个账号，没绑时跟着
 * Copilot CLI 当前登录的账号（在授权中心里按用户名和域名找）。定不下账号时说明原因，
 * 这时 ↻ 重读的是 CLI 的登录。
 */
const CopilotCliQuotaFooter: React.FC<CopilotCliQuotaFooterProps> = ({
  meta,
  renderAccount,
}) => {
  const { t } = useTranslation();
  const boundAccountId = resolveManagedAccountId(meta, "github_copilot");
  const {
    data: signedIn,
    isFetching,
    isPending,
    refetch,
  } = useCopilotCliSignedInAccount(!boundAccountId);

  if (boundAccountId) return <>{renderAccount(boundAccountId)}</>;
  if (isPending) return null;
  if (signedIn?.accountId) return <>{renderAccount(signedIn.accountId)}</>;
  const reason = signedIn
    ? t("copilot.quota.accountNotInAuthCenter", { login: signedIn.login })
    : t("copilot.quota.notSignedIn");
  return (
    <QuotaFooterView
      view={{ kind: "failed", reason }}
      loading={isFetching}
      refetch={refetch}
    />
  );
};

export default CopilotCliQuotaFooter;
