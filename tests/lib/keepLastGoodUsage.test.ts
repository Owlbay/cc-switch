import { describe, it, expect } from "vitest";
import {
  resolveDisplayUsage,
  KEEP_LAST_GOOD_MS,
  type LastGoodSnapshot,
} from "@/lib/query/queries";
import type { UsageResult } from "@/types";
import type { QuotaFailureKind } from "@/types/subscription";

// keep-last-good 的纯决策逻辑：仅后端标成"瞬时"（transient）的失败才在 KEEP_LAST_GOOD_MS
// 窗口内继续展示上一次成功；确定性失败（鉴权/空 key/未知供应商等）必须立即透出。
// 类别由后端取数处给出，这里不看报错文案。

const ok = (remaining: number): UsageResult => ({
  success: true,
  data: [{ remaining, unit: "USD" }],
});
// 默认是瞬时失败（上游 5xx），需要确定性失败时用 definite()。
const fail = (
  error = "API error (HTTP 502): bad gateway",
  failureKind: QuotaFailureKind | undefined = "transient",
): UsageResult => ({
  success: false,
  error,
  failureKind,
});
const definite = (
  error: string,
  failureKind: QuotaFailureKind | undefined = "configError",
): UsageResult => fail(error, failureKind);

const T0 = 1_000_000_000_000; // 任意基准时刻（ms）

describe("resolveDisplayUsage (keep-last-good)", () => {
  it("成功结果：原样展示并记录为 lastGood，lastQueriedAt=获取时刻", () => {
    const success = ok(42);
    const r = resolveDisplayUsage(success, T0, null, T0);
    expect(r.data).toBe(success);
    expect(r.lastQueriedAt).toBe(T0);
    expect(r.lastGood).toEqual({ data: success, at: T0 });
  });

  it("瞬时失败 + 窗口内有上次成功：继续展示成功值，lastQueriedAt 指向成功时刻", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const now = T0 + KEEP_LAST_GOOD_MS - 1; // 刚好仍在窗口内
    const r = resolveDisplayUsage(fail(), now, prev, now);
    expect(r.data).toBe(prev.data); // 展示的是上次成功
    expect(r.lastQueriedAt).toBe(T0); // 时间戳反映成功的年龄
    expect(r.lastGood).toBe(prev); // 失败不更新 lastGood
  });

  it("瞬时失败 + 上次成功已过期（>= 窗口）：展示失败本身", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const now = T0 + KEEP_LAST_GOOD_MS; // 边界：恰好到 10 分钟即过期
    const failure = fail();
    const r = resolveDisplayUsage(failure, now, prev, now);
    expect(r.data).toBe(failure);
    expect(r.lastQueriedAt).toBe(now);
    expect(r.lastGood).toBe(prev);
  });

  it("确定性失败（鉴权/空 key/未知供应商）：即使窗口内有上次成功也立即透出，并清空 lastGood", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const now = T0 + 1000; // 远在窗口内
    for (const failure of [
      definite("Authentication failed (HTTP 401)"),
      definite("API key is empty"),
      definite("Unknown coding plan provider"),
      definite("Login expired", "loginExpired"),
      definite("Token refresh pending", "tokenRefreshPending"),
      definite("Not signed in", "noCredentials"),
      definite("Not the current account", "unavailable"),
      // 没带类别的失败按确定性处理，报错文案长得像网络错误也一样
      definite("Network error: connection reset", undefined),
      definite("API error (HTTP 500): oops", undefined),
    ]) {
      const r = resolveDisplayUsage(failure, now, prev, now);
      expect(r.data).toBe(failure); // 不掩盖 → 透出确定性失败
      expect(r.lastQueriedAt).toBe(now);
      expect(r.lastGood).toBeNull(); // 旧快照已不可信 → 清空，防止后续被复活
    }
  });

  it("确定性失败清空 lastGood：随后的网络抖动不会复活旧成功", () => {
    // 成功 → 记录 lastGood
    const afterSuccess = resolveDisplayUsage(ok(42), T0, null, T0);
    expect(afterSuccess.lastGood).not.toBeNull();
    // 401 鉴权失败 → 透出失败并清空 lastGood
    const afterAuthFail = resolveDisplayUsage(
      definite("Authentication failed (HTTP 401)"),
      T0 + 1000,
      afterSuccess.lastGood,
      T0 + 1000,
    );
    expect(afterAuthFail.lastGood).toBeNull();
    // 随后一次网络抖动（瞬时）→ lastGood 已空 → 不复活旧成功，照常透出失败
    const netFail = fail();
    const afterBlip = resolveDisplayUsage(
      netFail,
      T0 + 2000,
      afterAuthFail.lastGood,
      T0 + 2000,
    );
    expect(afterBlip.data).toBe(netFail);
    expect(afterBlip.lastGood).toBeNull();
  });

  it("瞬时失败 + 从无成功记录：展示失败本身", () => {
    const failure = fail();
    const now = T0 + 5000;
    const r = resolveDisplayUsage(failure, now, null, now);
    expect(r.data).toBe(failure);
    expect(r.lastQueriedAt).toBe(now);
    expect(r.lastGood).toBeNull();
  });

  it("新的成功覆盖旧的 lastGood", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const fresh = ok(7);
    const now = T0 + 60_000;
    const r = resolveDisplayUsage(fresh, now, prev, now);
    expect(r.data).toBe(fresh);
    expect(r.lastGood).toEqual({ data: fresh, at: now });
  });

  it("加载中（raw=undefined）：data 为 undefined，lastGood 不变", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const r = resolveDisplayUsage(undefined, 0, prev, T0 + 1000);
    expect(r.data).toBeUndefined();
    expect(r.lastQueriedAt).toBeNull();
    expect(r.lastGood).toBe(prev);
  });

  it("dataUpdatedAt 为 0 的成功：用注入的 now 作为获取时刻", () => {
    const success = ok(1);
    const now = T0 + 123;
    const r = resolveDisplayUsage(success, 0, null, now);
    expect(r.lastGood).toEqual({ data: success, at: now });
  });

  it("429 限流：窗口内继续展示上次成功，且不清空 lastGood", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const now = T0 + 1000;
    const r = resolveDisplayUsage(
      fail("API error (HTTP 429): rate limited"),
      now,
      prev,
      now,
    );
    expect(r.data).toBe(prev.data); // 掩盖：继续展示上次成功
    expect(r.lastGood).toBe(prev); // 快照保留，抖动过去后可继续兜底
  });
});

// 订阅系 hooks（useSubscriptionQuota / useCodexOauthQuotaByAccountId）复用同一决策函数，
// 这里用 SubscriptionQuota 的形状锁定泛型行为。
describe("resolveDisplayUsage（SubscriptionQuota 形状）", () => {
  interface QuotaLike {
    success: boolean;
    error?: string | null;
    credentialStatus: string;
    queriedAt: number | null;
    failureKind?: QuotaFailureKind | null;
  }
  const quotaOk = (queriedAt: number): QuotaLike => ({
    success: true,
    error: null,
    credentialStatus: "valid",
    queriedAt,
  });
  const quotaFail = (
    error: string,
    failureKind: QuotaFailureKind,
  ): QuotaLike => ({
    success: false,
    error,
    credentialStatus: "valid",
    queriedAt: null,
    failureKind,
  });

  it("瞬时 5xx：窗口内继续展示上次成功的 quota（含其 queriedAt）", () => {
    const prev = { data: quotaOk(T0), at: T0 };
    const now = T0 + 1000;
    const r = resolveDisplayUsage(
      quotaFail("API error (HTTP 502): bad gateway", "transient"),
      now,
      prev,
      now,
    );
    expect(r.data).toBe(prev.data);
    expect(r.data?.queriedAt).toBe(T0); // 展示的相对时间指向旧成功
  });

  it("确定性失败（token 过期）：立即透出并清空 lastGood", () => {
    const prev = { data: quotaOk(T0), at: T0 };
    const now = T0 + 1000;
    const failure = quotaFail("OAuth token has expired", "loginExpired");
    const r = resolveDisplayUsage(failure, now, prev, now);
    expect(r.data).toBe(failure);
    expect(r.lastGood).toBeNull();
  });
});

// invoke reject（后端 Err：网络/超时/读体中断）时 react-query 保留上次成功 data，
// `rejected` 标志让这份"陈旧成功"走同一 keep-last-good 窗口（锚定上次成功时刻
// dataUpdatedAt），而不是无限期被当作新鲜成功展示——否则「彻底断网」反而比
// 「单次 5xx」掩盖更久。
describe("resolveDisplayUsage（rejected：reject 保留的旧成功按窗口过期）", () => {
  it("窗口内：继续展示旧成功；prevLastGood=null（组件重挂丢 ref）也从 dataUpdatedAt 补种", () => {
    const stale = ok(42); // react-query 保留的旧成功，dataUpdatedAt = 其成功时刻
    const now = T0 + KEEP_LAST_GOOD_MS - 1;
    const r = resolveDisplayUsage(stale, T0, null, now, { rejected: true });
    expect(r.data).toBe(stale);
    expect(r.lastQueriedAt).toBe(T0); // 相对时间指向上次真实成功
    expect(r.lastGood).toEqual({ data: stale, at: T0 });
  });

  it("超窗（>= keepMs）：不再展示旧成功（data 置空由调用方合成失败占位），快照保留不清空", () => {
    const stale = ok(42);
    const now = T0 + KEEP_LAST_GOOD_MS;
    const r = resolveDisplayUsage(stale, T0, null, now, { rejected: true });
    expect(r.data).toBeUndefined();
    expect(r.lastQueriedAt).toBe(T0);
    expect(r.lastGood).toEqual({ data: stale, at: T0 }); // reject 属瞬时，不清快照
  });

  it("reject 且从无成功（raw=undefined，首次查询即失败）：data 为 undefined，lastGood 不变", () => {
    const r = resolveDisplayUsage(undefined, 0, null, T0, { rejected: true });
    expect(r.data).toBeUndefined();
    expect(r.lastQueriedAt).toBeNull();
    expect(r.lastGood).toBeNull();
  });

  it("reject 但保留的是确定性失败结果：照旧立即透出并清空 lastGood（rejected 只作用于成功值）", () => {
    const prev: LastGoodSnapshot<UsageResult> = { data: ok(42), at: T0 };
    const failure = definite("Authentication failed (HTTP 401)");
    const r = resolveDisplayUsage(failure, T0 + 1000, prev, T0 + 1000, {
      rejected: true,
    });
    expect(r.data).toBe(failure);
    expect(r.lastGood).toBeNull();
  });

  it("rejected 未传（默认 false）：成功照常作为新鲜结果，既有语义不变", () => {
    const success = ok(7);
    const now = T0 + KEEP_LAST_GOOD_MS * 3; // 距 T0 很久也无妨：非 reject 的成功就是新鲜的
    const r = resolveDisplayUsage(success, now, null, now);
    expect(r.data).toBe(success);
    expect(r.lastGood).toEqual({ data: success, at: now });
  });
  // 后端在失败复用窗口里不重查，会把上一次成功的结果原样再给一遍（queriedAt 还是当时的）。
  // 窗口锚在 queriedAt 上：这样的结果来多少次都不把窗口往后挪。
  it("成功结果自带 queriedAt：窗口锚在查到的时刻，不随重复到达后移", () => {
    const queriedAt = T0;
    const reused = { ...ok(42), queriedAt };
    // 第 9 分钟后端又把同一份结果给了一遍
    const arrived = T0 + 9 * 60 * 1000;
    const seen = resolveDisplayUsage(reused, arrived, null, arrived);
    expect(seen.data).toBe(reused);
    expect(seen.lastGood).toEqual({ data: reused, at: queriedAt });

    // 第 10 分钟起后端按瞬时失败返回：上次成功已满 10 分钟，不再掩盖
    const now = T0 + KEEP_LAST_GOOD_MS;
    const failure = fail();
    const masked = resolveDisplayUsage(failure, now, seen.lastGood, now);
    expect(masked.data).toBe(failure);

    // 还在窗口内时照常掩盖
    const within = T0 + KEEP_LAST_GOOD_MS - 1;
    expect(
      resolveDisplayUsage(fail(), within, seen.lastGood, within).data,
    ).toBe(reused);

    // reject 分支同样按 queriedAt：react-query 留着的是那份重复到达的旧结果
    const rejected = resolveDisplayUsage(reused, arrived, null, now, {
      rejected: true,
    });
    expect(rejected.data).toBeUndefined();
    expect(rejected.lastGood).toEqual({ data: reused, at: queriedAt });
  });

  it("queriedAt 缺失、为 0 或晚于到达时刻：按到达时刻", () => {
    for (const queriedAt of [undefined, null, 0, T0 + 5_000]) {
      const success = { ...ok(42), queriedAt };
      const r = resolveDisplayUsage(success, T0, null, T0);
      expect(r.lastGood?.at, String(queriedAt)).toBe(T0);
    }
  });
});
