import React, { type ReactNode } from "react";
import { useIsFetching, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import type { QuotaDisplay } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import { QuotaFooterView } from "@/components/quota/QuotaFooter";
import { providerQuotaSourcesQueryOptions } from "@/lib/query/quotaSource";

interface CopilotCliQuotaFooterProps {
  appId: AppId;
  /** 后端解析好的展示方式：要查的账号，定不出账号时 CLI 当前登录的用户名 */
  display: Extract<QuotaDisplay, { kind: "copilotCli" }>;
  /** 账号定下来后，按 Copilot 账号画通用额度区（登记表传进来） */
  renderAccount: (accountId: string) => ReactNode;
}

/**
 * GitHub Copilot CLI 官方卡的 Premium 额度：绑了授权中心账号就查那个账号，没绑时跟着
 * Copilot CLI 当前登录的账号（在授权中心里按用户名和域名找）。查哪个号由后端随额度来源定好；
 * 定不下账号时说明原因，这时 ↻ 让后端重读 CLI 的登录、重新解析来源。
 */
const CopilotCliQuotaFooter: React.FC<CopilotCliQuotaFooterProps> = ({
  appId,
  display,
  renderAccount,
}) => {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { queryKey } = providerQuotaSourcesQueryOptions(appId);
  const resolving = useIsFetching({ queryKey }) > 0;

  if (display.accountId) return <>{renderAccount(display.accountId)}</>;
  const reason = display.cliLogin
    ? t("copilot.quota.accountNotInAuthCenter", { login: display.cliLogin })
    : t("copilot.quota.notSignedIn");
  return (
    <QuotaFooterView
      view={{ kind: "failed", reason }}
      loading={resolving}
      refetch={() => queryClient.invalidateQueries({ queryKey })}
    />
  );
};

export default CopilotCliQuotaFooter;
