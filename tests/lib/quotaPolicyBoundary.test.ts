import fs from "node:fs";
import path from "node:path";
import ts from "typescript";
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

function filesMatching(
  pattern: RegExp,
  allowed: string[],
  within: (name: string) => boolean = () => true,
): string[] {
  return files
    .filter(
      ({ name, text }) =>
        within(name) && !allowed.includes(name) && pattern.test(text),
    )
    .map(({ name }) => name);
}

/** 发额度请求、画额度的地方：`skipCache` 这种通用的名字只在这些目录里才是额度的旁路。 */
const QUOTA_DIRS = [
  "lib/query/",
  "lib/api/",
  "components/quota/",
  "components/providers/",
  "components/settings/auth/",
  "hooks/",
];
const inQuotaDirs = (name: string) =>
  QUOTA_DIRS.some((dir) => name.startsWith(dir));

const sourceFile = (name: string, text: string) =>
  ts.createSourceFile(
    name,
    text,
    ts.ScriptTarget.Latest,
    true,
    name.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS,
  );

function walk(node: ts.Node, visit: (node: ts.Node) => void) {
  visit(node);
  node.forEachChild((child) => walk(child, visit));
}

/** 调用的是谁：`fn(...)` 记成 `fn`，`api.method(...)` 记成 `api.method`。 */
function calleeName(call: ts.CallExpression): string | undefined {
  const callee = call.expression;
  if (ts.isIdentifier(callee)) return callee.text;
  if (
    ts.isPropertyAccessExpression(callee) &&
    ts.isIdentifier(callee.expression)
  ) {
    return `${callee.expression.text}.${callee.name.text}`;
  }
  return undefined;
}

const takesTrigger = (fn: ts.SignatureDeclaration) =>
  fn.parameters.some(
    (parameter) =>
      ts.isIdentifier(parameter.name) && parameter.name.text === "trigger",
  );

/**
 * `src/lib/api/` 里带 `trigger` 参数的就是额度命令：对象上的方法记成 `api.method`；导出的
 * 函数记成函数名，经 `export * as ns from "./file"` 再导出的另记一份 `ns.函数名`。Copilot 的
 * 两个用量接口不经后端的统一刷新入口、没有 `trigger`，单独列出：它们只靠前端把关。
 */
function quotaFetchers(): Set<string> {
  const fetchers = new Set(["copilotGetUsage", "copilotGetUsageForAccount"]);
  const index = files.find(({ name }) => name === "lib/api/index.ts")?.text;
  const namespaces = new Map(
    [...(index ?? "").matchAll(/export \* as (\w+) from "\.\/(\w+)"/g)].map(
      (match): [string, string] => [`lib/api/${match[2]}.ts`, match[1]],
    ),
  );
  for (const { name, text } of files) {
    if (!name.startsWith("lib/api/")) continue;
    walk(sourceFile(name, text), (node) => {
      if (ts.isFunctionDeclaration(node)) {
        if (!node.name || !takesTrigger(node)) return;
        fetchers.add(node.name.text);
        const namespace = namespaces.get(name);
        if (namespace) fetchers.add(`${namespace}.${node.name.text}`);
        return;
      }
      if (!ts.isPropertyAssignment(node) && !ts.isMethodDeclaration(node)) {
        return;
      }
      const fn = ts.isPropertyAssignment(node) ? node.initializer : node;
      if (!ts.isFunctionLike(fn) || !takesTrigger(fn)) return;
      const holder = node.parent.parent;
      if (
        ts.isIdentifier(node.name) &&
        ts.isVariableDeclaration(holder) &&
        ts.isIdentifier(holder.name)
      ) {
        fetchers.add(`${holder.name.text}.${node.name.text}`);
      }
    });
  }
  return fetchers;
}

/** 这段源码里不在 `useQuotaQuery(...)` 调用之内的额度取数调用。 */
function ungatedQuotaFetches(
  name: string,
  text: string,
  fetchers: Set<string>,
): string[] {
  const found: string[] = [];
  walk(sourceFile(name, text), (node) => {
    if (!ts.isCallExpression(node)) return;
    const callee = calleeName(node);
    if (!callee || !fetchers.has(callee)) return;
    for (let parent = node.parent; parent; parent = parent.parent) {
      if (
        ts.isCallExpression(parent) &&
        calleeName(parent) === "useQuotaQuery"
      ) {
        return;
      }
    }
    found.push(`${name}: ${callee}`);
  });
  return found;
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
      // `skipCache` 在别的功能里是个普通名字，只在发额度请求的目录里查
      const within = what.startsWith("a skip-cache") ? inQuotaDirs : undefined;
      expect(filesMatching(pattern, [], within), what).toEqual([]);
    }
  });

  // 「只手动查询额度」在前端由 `useQuotaQuery` 把关。经后端统一刷新入口的额度命令还有后端
  // 那一道；Copilot 的用量接口没有，绕开 `useQuotaQuery` 就完全不受这个开关管了。
  it("every quota fetch is issued from inside useQuotaQuery", () => {
    const fetchers = quotaFetchers();
    for (const expected of [
      "copilotGetUsage",
      "copilotGetUsageForAccount",
      "subscriptionApi.getQuota",
      "subscriptionApi.getCodexOauthQuota",
      "subscriptionApi.getXaiOauthQuota",
      "subscriptionApi.getClaudeAccountQuota",
      "subscriptionApi.getAgyAccountQuota",
      "kimiOAuthApi.quota",
      "authApi.codebuddyAccountQuota",
      "authApi.workbuddyAccountQuota",
    ]) {
      expect(fetchers, expected).toContain(expected);
    }
    // 查的是发查询的地方：`lib/query/` 下的 hook，和别处自己用 react-query 发查询的文件。
    // 用户点「测试」时直接调一次命令（用量配置弹窗，带着 `manual`）不是自动查询，不在此列
    const issuesQueries = ({ name, text }: { name: string; text: string }) =>
      !name.startsWith("lib/api/") &&
      (name.startsWith("lib/query/") ||
        /\b(useQuery|useQueries|useQuotaQuery)\b/.test(text));
    const violations = files
      .filter(issuesQueries)
      .flatMap(({ name, text }) => ungatedQuotaFetches(name, text, fetchers));
    expect(violations).toEqual([]);
  });

  it("the useQuotaQuery guard tells a gated fetch from a bare one", () => {
    const fetchers = new Set(["copilotGetUsage", "subscriptionApi.getQuota"]);
    const check = (text: string) =>
      ungatedQuotaFetches("sample.ts", text, fetchers);
    expect(
      check(`
        export const useA = (id: string) =>
          useQuotaQuery({
            queryKey: ["a", id],
            queryFn: async (trigger) => {
              const usage = await copilotGetUsage();
              return subscriptionApi.getQuota(id, trigger) ?? usage;
            },
          });
      `),
    ).toEqual([]);
    expect(
      check(`
        export const useB = () =>
          useQuery({ queryKey: ["b"], queryFn: () => copilotGetUsage() });
        export const once = () => subscriptionApi.getQuota("claude", "auto");
        // 别的对象上同名的方法、只是提到名字都不算
        const key = subscriptionKeys.getQuota("x");
        const ref = copilotGetUsage;
      `),
    ).toEqual([
      "sample.ts: copilotGetUsage",
      "sample.ts: subscriptionApi.getQuota",
    ]);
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
