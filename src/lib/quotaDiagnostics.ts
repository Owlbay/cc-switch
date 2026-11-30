import type { QuotaDiagnostics, QuotaSourceKey } from "@/lib/api/subscription";

/**
 * 账号 id、供应商 id 打码：
 * - 邮箱形（带 `@`）的本地部分只留首字符，域名只留顶级域：`a***@***.com`；
 * - 其余 16 位及以上留前后各 4 位，12–15 位留前后各 2 位，更短的只留开头 2 位
 *   （两位以内的整个不露）。
 */
export function maskQuotaId(id: string): string {
  const at = id.lastIndexOf("@");
  if (at >= 0) {
    const domain = id.slice(at + 1);
    const dot = domain.lastIndexOf(".");
    const topLevel = dot >= 0 ? domain.slice(dot) : "";
    return `${id.slice(0, Math.min(at, 1))}***@***${topLevel}`;
  }
  if (id.length >= 16) return `${id.slice(0, 4)}…${id.slice(-4)}`;
  if (id.length >= 12) return `${id.slice(0, 2)}…${id.slice(-2)}`;
  return id.length > 2 ? `${id.slice(0, 2)}…` : "…";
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
 * 后端的额度诊断信息 → 可以贴进 issue 的几行文字：
 * - 「只手动查询额度」开没开；
 * - 仓库里每个键的种类、形状、成功与否、现在还展不展示、时间戳、失败类别；
 * - 界面上显示着的各应用下，每张查额度的卡解析到的来源（键、展示种类、是不是官方接口；
 *   定不出账号的写 `key=-`）。
 *
 * 不含额度数值，账号和供应商 id 打码。
 */
export function formatQuotaDiagnostics(
  diagnostics: QuotaDiagnostics,
  now = Date.now(),
): string {
  const { manualOnly, entries, sources } = diagnostics;
  const snapshots = entries
    .map(
      (entry) =>
        `${describeKey(entry.key)} | shape=${entry.shape} | ${
          entry.success ? "ok" : "failed"
        } | shown=${entry.shown ? "yes" : "no"} | lastSuccess=${timestamp(
          entry.lastSuccessAt,
        )} | lastAttempt=${timestamp(entry.lastAttemptAt)} | failure=${
          entry.failure ?? "-"
        }`,
    )
    .sort();
  const cards = sources
    .map(
      (source) =>
        `card app=${source.app} id=${maskQuotaId(source.providerId)} | display=${
          source.displayKind
        } | official=${source.officialApi ? "yes" : "no"} | key=${
          source.key ? describeKey(source.key) : "-"
        }`,
    )
    .sort();
  return [
    `CC Switch quota snapshots: ${entries.length} @ ${timestamp(now)}`,
    `manual-only: ${manualOnly ? "on" : "off"}`,
    ...snapshots,
    `quota sources: ${sources.length}`,
    ...cards,
  ].join("\n");
}
