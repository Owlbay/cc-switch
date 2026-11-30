import { describe, expect, it } from "vitest";
import { appHas } from "@/config/appSpecs";
import type { AppId } from "@/lib/api/types";
import type { Provider } from "@/types";
import {
  isOfficialCard,
  isOfficialSubscriptionCard,
} from "@/utils/providerCapabilities";
import fixture from "../config/quotaSources.json";

// 「是不是官方卡」后端只在来源解析里判断（`services/quota/source.rs` 的 `is_official_card`），
// 前端的卡片副标题、「配置用量查询」入口、用量配置弹窗另有一份 `isOfficialCard`。夹具里每张
// 卡的 `official` 是后端测试拿真实函数算出来的（`frontend_parity_tests.rs`），这里逐张比对。
const cases = fixture.cards.flatMap((card) =>
  Object.entries(card.official).map(
    ([appId, official]) =>
      [card.provider as unknown as Provider, appId as AppId, official] as const,
  ),
);

const describeCard = (provider: Provider, appId: AppId) =>
  `${appId} / ${provider.id} ${JSON.stringify({
    category: provider.category ?? null,
    settingsConfig: provider.settingsConfig,
  })}`;

describe("official card detection matches the backend", () => {
  it("covers every app the backend decides by settings, both ways", () => {
    for (const appId of [
      "claude",
      "codex",
      "gemini",
      "agy",
      "copilot",
      "kimi",
    ]) {
      const answers = new Set(
        cases
          .filter(([, app]) => app === appId)
          .map(([, , official]) => official),
      );
      expect([...answers].sort(), appId).toEqual([false, true]);
    }
    // 不按配置认的应用：没写 category 就不是官方卡
    expect(
      cases.some(
        ([provider, app, official]) =>
          app === "grokbuild" && !provider.category && official === false,
      ),
    ).toBe(true);
  });

  it("isOfficialCard agrees with the backend on every fixture card", () => {
    const mismatches = cases
      .filter(
        ([provider, appId, official]) =>
          isOfficialCard(provider, appId) !== official,
      )
      .map(
        ([provider, appId, official]) =>
          `${describeCard(provider, appId)}: backend says ${official}`,
      );
    expect(mismatches).toEqual([]);
  });

  // 用量配置弹窗的口径：官方卡、且这个应用有官方订阅额度
  it("isOfficialSubscriptionCard agrees with the backend on every fixture card", () => {
    const mismatches = cases
      .filter(
        ([provider, appId, official]) =>
          isOfficialSubscriptionCard(provider, appId) !==
          (official && appHas(appId, "officialSubscription")),
      )
      .map(([provider, appId]) => describeCard(provider, appId));
    expect(mismatches).toEqual([]);
  });
});
