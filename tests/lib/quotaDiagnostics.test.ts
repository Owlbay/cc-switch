import { describe, expect, it } from "vitest";
import type { QuotaEntrySummary } from "@/lib/api/subscription";
import { formatQuotaDiagnostics, maskQuotaId } from "@/lib/quotaDiagnostics";

describe("quota diagnostics", () => {
  it("keeps only the ends of an id, and less of a short one", () => {
    expect(maskQuotaId("user-1234567890abcdef")).toBe("user…cdef");
    expect(maskQuotaId("123456789012")).toBe("1234…9012");
    // 太短的 id 留前后各 4 位就等于全露出来
    expect(maskQuotaId("default")).toBe("de…");
    expect(maskQuotaId("abc")).toBe("…");
  });

  it("lists each snapshot's key, shape, outcome, times and failure kind", () => {
    const entries: QuotaEntrySummary[] = [
      {
        key: {
          kind: "provider",
          app: "claude",
          providerId: "relay-provider-0001",
        },
        shape: "script",
        success: false,
        lastSuccessAt: null,
        lastAttemptAt: Date.UTC(2026, 10, 30, 8, 0, 0),
        failure: "transient",
      },
      {
        key: {
          kind: "account",
          service: "codex",
          accountId: "alice@example.com",
        },
        shape: "subscription",
        success: true,
        lastSuccessAt: Date.UTC(2026, 10, 30, 7, 0, 0),
        lastAttemptAt: Date.UTC(2026, 10, 30, 7, 0, 0),
        failure: null,
      },
      {
        key: { kind: "clientLogin", app: "gemini" },
        shape: "subscription",
        success: true,
        lastSuccessAt: 0,
        lastAttemptAt: 0,
        failure: null,
      },
    ];

    const text = formatQuotaDiagnostics(entries, Date.UTC(2026, 10, 30, 9));
    expect(text.split("\n")).toEqual([
      "CC Switch quota snapshots: 3 @ 2026-11-30T09:00:00.000Z",
      "account service=codex id=alic….com | shape=subscription | ok | lastSuccess=2026-11-30T07:00:00.000Z | lastAttempt=2026-11-30T07:00:00.000Z | failure=-",
      "clientLogin app=gemini | shape=subscription | ok | lastSuccess=1970-01-01T00:00:00.000Z | lastAttempt=1970-01-01T00:00:00.000Z | failure=-",
      "provider app=claude id=rela…0001 | shape=script | failed | lastSuccess=- | lastAttempt=2026-11-30T08:00:00.000Z | failure=transient",
    ]);
    // 账号、供应商的完整 id 不出现在复制出去的文字里
    expect(text).not.toContain("alice@example.com");
    expect(text).not.toContain("relay-provider-0001");
  });

  it("still says so when the store is empty", () => {
    expect(formatQuotaDiagnostics([], 0)).toBe(
      "CC Switch quota snapshots: 0 @ 1970-01-01T00:00:00.000Z",
    );
  });
});
