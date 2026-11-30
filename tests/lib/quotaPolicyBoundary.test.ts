import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

// 额度什么时候自己去查、多久之内不重查，只有两处决定：前端的 `quotaPolicy.ts`（「只手动
// 查询额度」时 hook 不自己发请求）和后端的统一刷新入口（策略、复用窗口、强制刷新）。别的
// 文件再去读这个设置、或者自己攒一个复用窗口 / 强制刷新的旁路，两边就又会走岔。

const SRC = path.resolve(__dirname, "../../src");
const POLICY = "lib/query/quotaPolicy.ts";

function sourceFiles(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sourceFiles(full, out);
    else if (/\.(ts|tsx)$/.test(entry.name)) out.push(full);
  }
  return out;
}

const files = sourceFiles(SRC).map((file) => ({
  name: path.relative(SRC, file).split(path.sep).join("/"),
  text: fs.readFileSync(file, "utf8"),
}));

function filesMatching(pattern: RegExp, allowed: string[]): string[] {
  return files
    .filter(({ name, text }) => !allowed.includes(name) && pattern.test(text))
    .map(({ name }) => name);
}

describe("quota refresh policy lives in quotaPolicy.ts and the backend", () => {
  it("only quotaPolicy.ts reads the manual-only setting", () => {
    expect(
      filesMatching(/officialQuotaManualOnly/, [
        POLICY,
        // 设置的类型定义
        "types.ts",
        // 这个设置自己的开关：显示它、保存它
        "components/settings/auth/AutoQuotaToggle.tsx",
      ]),
    ).toEqual([]);
  });

  it("quota hooks do not apply the policy themselves", () => {
    expect(
      filesMatching(/\buseQuotaPolicy\b|\bisManualIdle\b/, [POLICY]),
    ).toEqual([]);
  });

  it("the frontend keeps no reuse window or force-refresh side channel", () => {
    const patterns: [string, RegExp][] = [
      ["a force-refresh counter", /ForceRefreshEpoch|QuotaForceRefresh/],
      ["a skip-cache flag for quota commands", /\bskipCache\b/],
      [
        "a reuse-window constant",
        /\bQUOTA_\w*(REUSE|CACHE_TTL|MAX_AGE)\w*\b|\b\w*QUOTA_REUSE\w*\b/,
      ],
      [
        "a force flag on a quota command",
        /(codebuddy|workbuddy)AccountQuota\([^)]*\b(true|false|force)\b/,
      ],
    ];
    for (const [what, pattern] of patterns) {
      expect(filesMatching(pattern, []), what).toEqual([]);
    }
  });

  it("the guard patterns catch what they are meant to", () => {
    const caught: [RegExp, string][] = [
      [/officialQuotaManualOnly/, "data?.officialQuotaManualOnly === true"],
      [
        /ForceRefreshEpoch|QuotaForceRefresh/,
        "let codebuddyForceRefreshEpoch = 0;",
      ],
      [
        /ForceRefreshEpoch|QuotaForceRefresh/,
        "export function markWorkBuddyQuotaForceRefresh() {",
      ],
      [/\bskipCache\b/, "authApi.workbuddyAccountQuota(accountId!, skipCache)"],
      [
        /\bQUOTA_\w*(REUSE|CACHE_TTL|MAX_AGE)\w*\b|\b\w*QUOTA_REUSE\w*\b/,
        "const AGY_QUOTA_REUSE_MS = 20_000;",
      ],
    ];
    for (const [pattern, line] of caught) {
      expect(pattern.test(line), line).toBe(true);
    }
  });
});
