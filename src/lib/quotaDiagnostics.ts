import type { QuotaEntrySummary, QuotaSourceKey } from "@/lib/api/subscription";

/** 账号 id、供应商 id 只留前后各 4 位；太短的留不出两头，只留开头两位。 */
export function maskQuotaId(id: string): string {
  if (id.length >= 12) return `${id.slice(0, 4)}…${id.slice(-4)}`;
  return id.length >= 4 ? `${id.slice(0, 2)}…` : "…";
}

function describeKey(key: QuotaSourceKey): string {
  switch (key.kind) {
    case "clientLogin":
      return `clientLogin app=${key.app}`;
    case "account":
      return `account service=${key.service} id=${maskQuotaId(key.accountId)}`;
    case "provider":
      return `provider app=${key.app} id=${maskQuotaId(key.providerId)}`;
  }
}

const timestamp = (ms: number | null) =>
  ms === null ? "-" : new Date(ms).toISOString();

/**
 * 后端额度仓库的快照清单 → 可以贴进 issue 的几行文字：每个键的种类、形状、成功与否、
 * 时间戳、失败类别。不含额度数值，账号和供应商 id 打码。
 */
export function formatQuotaDiagnostics(
  entries: QuotaEntrySummary[],
  now = Date.now(),
): string {
  const lines = entries
    .map(
      (entry) =>
        `${describeKey(entry.key)} | shape=${entry.shape} | ${
          entry.success ? "ok" : "failed"
        } | lastSuccess=${timestamp(entry.lastSuccessAt)} | lastAttempt=${timestamp(
          entry.lastAttemptAt,
        )} | failure=${entry.failure ?? "-"}`,
    )
    .sort();
  return [
    `CC Switch quota snapshots: ${entries.length} @ ${timestamp(now)}`,
    ...lines,
  ].join("\n");
}
