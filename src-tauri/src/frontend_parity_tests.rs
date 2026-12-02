//! Constants the frontend keeps its own copy of. `tests/config/backendConstants.json`
//! is generated here; `tests/config/backendConstants.test.ts` checks the frontend
//! copies against it, so changing either side alone fails a test. After an
//! intended change, regenerate with
//! `CC_SWITCH_UPDATE_GOLDEN=1 cargo test backend_constants_match_shared_fixture`
//! and update the frontend copy.
//!
//! `tests/config/quotaSources.json` is generated the same way by
//! `quota_sources_match_shared_fixture`: provider cards and the quota source the
//! real `quota::resolve` gives each of them. Frontend card tests read their
//! quota sources from it instead of re-implementing the backend's rules.
use crate::app_config::AppType;
use serde_json::{json, Map, Value};

/// Base URLs whose coding-plan detection both sides must agree on.
const CODING_PLAN_URLS: &[&str] = &[
    "https://api.kimi.com/coding/",
    "HTTPS://API.KIMI.COM/CODING/v1",
    // 海外/Global 变体（api.kimi.ai）：Kimi For Coding Global 预设，形态同国内
    "https://api.kimi.ai/coding",
    "https://api.kimi.ai/coding/",
    "HTTPS://API.KIMI.AI/CODING/v1",
    // 近似 host 出现在路径或子域里不算数（前端 regex 同样不命中）
    "https://api.kimi.ai.evil.example/coding",
    "https://open.bigmodel.cn/api/anthropic",
    "https://api.z.ai/api/anthropic",
    "https://api.minimaxi.com/anthropic",
    "https://api.minimax.io/anthropic",
    "https://api.minimax.cn/v1",
    "https://api.minimax.cn.example.com/v1",
    "https://zenmux.ai/api/anthropic",
    "https://ark.cn-beijing.volces.com/api/plan/v3",
    "https://ark.cn-beijing.volces.com/api/coding",
    "https://ark.cn-beijing.volces.com/api/v3",
    "https://opencode.ai/zen/go/v1",
    "https://opencode.ai/inference/go/anthropic",
    "https://opencode.ai/zen/v1",
    "https://api.commandcode.ai/provider",
    "https://api.commandcode.ai/provider/v1",
    // /providers continues past the /provider path boundary, so detection
    // must return null (same rule as the frontend regex).
    "https://api.commandcode.ai/providers",
    "https://ollama.com",
    "https://ollama.com/v1",
    // Local Ollama has no plan quota; a look-alike host or ollama.com in a
    // path must not be mistaken for Ollama Cloud.
    "http://localhost:11434",
    "https://ollama.com.example.com/v1",
    "https://proxy.example.com/ollama.com/v1",
    "https://token-plan-cn.xiaomimimo.com/anthropic",
    "https://token-plan-cn.xiaomimimo.com/v1",
    // MiMo pay-as-you-go uses a different key and is a balance provider, not a plan.
    "https://api.xiaomimimo.com/anthropic",
    "https://api.openai.com/v1",
    // Hosts are matched on label boundaries (port and trailing dot allowed);
    // a plan host inside a relay's path or query, or a look-alike suffix, is not.
    "https://api.kimi.com:443/coding/v1",
    "https://opencode.ai./zen/go",
    "https://relay.example.com/api.kimi.com/coding/v1",
    "https://relay.example.com/v1?upstream=https://open.bigmodel.cn",
    "https://api.z.ai.relay.example.com/api/anthropic",
    "https://zenmux.example.com/api",
    "https://relay.example.com/ark.cn-beijing.volces.com/api/plan/v3",
    "https://relay.example.com/api.commandcode.ai/provider",
    // A schemeless URL carrying a plan URL in its query is the relay, not the plan.
    "relay.example.com/v1?upstream=https://api.kimi.com/coding",
    "api.kimi.com/v1?next=https://relay.example.com/coding",
];

/// Base URLs whose balance-provider detection both sides must agree on.
const BALANCE_URLS: &[&str] = &[
    "https://api.deepseek.com",
    "https://api.deepseek.com/v1",
    "https://api.stepfun.ai/v1",
    "https://api.stepfun.com/v1",
    "https://api.siliconflow.cn/v1",
    "https://api.siliconflow.com/v1",
    "https://openrouter.ai/api/v1",
    "https://api.novita.ai/openai",
    "https://api.xiaomimimo.com/anthropic",
    "https://api.xiaomimimo.com/v1",
    // The MiMo Token Plan host takes a tp- key that cannot read the account balance.
    "https://token-plan-cn.xiaomimimo.com/v1",
    "HTTPS://API.DEEPSEEK.COM:443/v1",
    "https://api.deepseek.com./v1",
    // A balance host inside a relay's path or query, or a look-alike suffix, is the relay.
    "https://relay.example.com/openrouter.ai/api/v1",
    "https://relay.example.com/v1?upstream=https://api.novita.ai",
    "https://api.deepseek.com.relay.example.com/v1",
    "https://notopenrouter.ai/api/v1",
    "relay.example.com/v1?upstream=https://api.stepfun.ai",
    // Any URL scheme is stripped, not only http(s).
    "wss://api.deepseek.com/v1",
    "https://api.openai.com/v1",
];

/// Header values whose validity both sides must agree on: trimmed-empty means
/// unset, and only control characters other than tab are rejected.
const USER_AGENT_SAMPLES: &[&str] = &[
    "",
    "   ",
    "Mozilla/5.0 (X11; Linux x86_64)",
    " padded/1.0 ",
    "tab\tinside",
    "café/1.0",
    "客户端/2.0",
    "line\nbreak",
    "carriage\rreturn",
    "nul\u{0}byte",
    "escape\u{1b}[0m",
    "delete\u{7f}",
];

/// Cards whose "must route through the local proxy" answer both sides must
/// agree on, checked in every tray app.
fn routing_cards() -> Vec<(&'static str, Value)> {
    let codex_config = |wire_api: &str| {
        json!({
            "auth": {"OPENAI_API_KEY": "sk"},
            "config": format!(
                "model_provider = \"x\"\n[model_providers.x]\nbase_url = \"https://x.example/v1\"\nwire_api = \"{wire_api}\"\n"
            )
        })
    };
    let card = |meta: Value, settings: Value| json!({"id": "p1", "name": "P1", "settingsConfig": settings, "meta": meta});
    let mut official_copilot = card(json!({"providerType": "github_copilot"}), json!({}));
    official_copilot["category"] = json!("official");
    vec![
        ("plain", card(json!({}), json!({}))),
        (
            "copilot",
            card(json!({"providerType": "github_copilot"}), json!({})),
        ),
        (
            "openai_chat",
            card(json!({"apiFormat": "openai_chat"}), json!({})),
        ),
        (
            "anthropic",
            card(json!({"apiFormat": "anthropic"}), json!({})),
        ),
        ("full_url", card(json!({"isFullUrl": true}), json!({}))),
        ("codex_chat_wire", card(json!({}), codex_config("chat"))),
        (
            "codex_responses_wire",
            card(json!({}), codex_config("responses")),
        ),
        (
            "desktop_proxy_mode",
            card(json!({"claudeDesktopMode": "proxy"}), json!({})),
        ),
        ("official_copilot", official_copilot),
    ]
}

/// Saved `appOrder` values whose resolved order both sides must agree on.
const APP_ORDER_SAMPLES: &[&[&str]] = &[
    &[],
    &["codex", "claude", "agy", "grokbuild"],
    &["zcode", "gemini"],
    // 重复的、不认识的、别名（claude_desktop 不是应用 ID）都忽略
    &[
        "agy",
        "agy",
        "future-app",
        "claude_desktop",
        "claude-desktop",
    ],
];

/// 额度相关的枚举，前端各手抄了一份联合类型（`src/lib/api/subscription.ts`、
/// `src/types/subscription.ts`）并按展示方式、账号服务登记额度。每个函数里的 `match` 没有
/// `_` 分支：新增变体时这里编译不过，把它加进列表、重新生成夹具，前端的测试就会要求补上。
mod quota_enums {
    use crate::provider_identity::{AccountBinding, AccountUnresolved, CardKind, UsageTemplates};
    use crate::services::quota::{
        CopilotItem, QuotaAccountService, QuotaDisplay, QuotaFailureKind, QuotaLineSubject,
        QuotaLineValue, QuotaShape, QuotaViewStatus, TierGroup,
    };
    use serde_json::{json, Value};

    fn account_services() -> Vec<QuotaAccountService> {
        use QuotaAccountService::*;
        let all = vec![Codex, Claude, Xai, Agy, Copilot, Kimi, Codebuddy, Workbuddy];
        for service in &all {
            match service {
                Codex | Claude | Xai | Agy | Copilot | Kimi | Codebuddy | Workbuddy => {}
            }
        }
        all
    }

    fn failure_kinds() -> Vec<QuotaFailureKind> {
        use QuotaFailureKind::*;
        let all = vec![
            LoginExpired,
            TokenRefreshPending,
            NoCredentials,
            ConfigError,
            Transient,
            Unavailable,
        ];
        for kind in &all {
            match kind {
                LoginExpired | TokenRefreshPending | NoCredentials | ConfigError | Transient
                | Unavailable => {}
            }
        }
        all
    }

    fn shapes() -> Vec<QuotaShape> {
        use QuotaShape::*;
        let all = vec![Subscription, Script, Copilot, Codebuddy, Workbuddy];
        for shape in &all {
            match shape {
                Subscription | Script | Copilot | Codebuddy | Workbuddy => {}
            }
        }
        all
    }

    fn displays() -> Vec<QuotaDisplay> {
        use QuotaDisplay::*;
        let id = || "a".to_string();
        let all = vec![
            CopilotCli {
                account_id: None,
                cli_login: None,
            },
            Copilot { account_id: None },
            CodexAccount { account_id: None },
            XaiAccount { account_id: None },
            Workbuddy { account_id: None },
            Codebuddy { account_id: None },
            Kimi { account_id: id() },
            ClaudeAccount { account_id: id() },
            AgyAccount { account_id: id() },
            ClientLogin,
            Script { multi_plan: false },
        ];
        for display in &all {
            match display {
                CopilotCli { .. }
                | Copilot { .. }
                | CodexAccount { .. }
                | XaiAccount { .. }
                | Workbuddy { .. }
                | Codebuddy { .. }
                | Kimi { .. }
                | ClaudeAccount { .. }
                | AgyAccount { .. }
                | ClientLogin
                | Script { .. } => {}
            }
        }
        all
    }

    fn card_kinds() -> Vec<CardKind> {
        use CardKind::*;
        let all = vec![
            Plain,
            CopilotCliOfficial,
            CopilotProxy,
            CodexNativeLogin,
            CodexAccount,
            CodexOAuth,
            GrokAccount,
            XaiOAuth,
            WorkbuddyOfficial,
            CodebuddyOfficial,
            KimiOfficial,
            ClaudeAccount,
            AgyOfficial,
        ];
        for kind in &all {
            match kind {
                Plain | CopilotCliOfficial | CopilotProxy | CodexNativeLogin | CodexAccount
                | CodexOAuth | GrokAccount | XaiOAuth | WorkbuddyOfficial | CodebuddyOfficial
                | KimiOfficial | ClaudeAccount | AgyOfficial => {}
            }
        }
        all
    }

    fn account_bindings() -> Vec<AccountBinding> {
        use AccountBinding::*;
        let all = vec![Explicit, FollowsDefault, FollowsClientLogin];
        for binding in &all {
            match binding {
                Explicit | FollowsDefault | FollowsClientLogin => {}
            }
        }
        all
    }

    fn unresolved_reasons() -> Vec<AccountUnresolved> {
        use AccountUnresolved::*;
        let all = vec![
            NotBound,
            NoDefaultAccount,
            ClientNotSignedIn,
            ClientAccountNotInAuthCenter {
                login: "a".to_string(),
            },
            ClientLoginUnknown,
        ];
        for reason in &all {
            match reason {
                NotBound
                | NoDefaultAccount
                | ClientNotSignedIn
                | ClientAccountNotInAuthCenter { .. }
                | ClientLoginUnknown => {}
            }
        }
        all
    }

    fn usage_templates() -> Vec<UsageTemplates> {
        use UsageTemplates::*;
        let all = vec![Copilot, OfficialSubscription, Script];
        for templates in &all {
            match templates {
                Copilot | OfficialSubscription | Script => {}
            }
        }
        all
    }

    fn view_statuses() -> Vec<QuotaViewStatus> {
        use QuotaViewStatus::*;
        let all = vec![Lines, Failed, Hidden];
        for status in &all {
            match status {
                Lines | Failed | Hidden => {}
            }
        }
        all
    }

    fn tier_groups() -> Vec<TierGroup> {
        use TierGroup::*;
        let all = vec![
            FiveHour,
            Weekly,
            Fable,
            Monthly,
            KimiMonthlyTotal,
            KimiMonthlyCode,
            Credits,
            GeminiPro,
            GeminiFlash,
            GeminiFlashLite,
            Premium,
            AgyGeminiFiveHour,
            AgyGeminiWeekly,
            AgyThirdPartyFiveHour,
            AgyThirdPartyWeekly,
            AgyArgon,
        ];
        for group in &all {
            match group {
                FiveHour
                | Weekly
                | Fable
                | Monthly
                | KimiMonthlyTotal
                | KimiMonthlyCode
                | Credits
                | GeminiPro
                | GeminiFlash
                | GeminiFlashLite
                | Premium
                | AgyGeminiFiveHour
                | AgyGeminiWeekly
                | AgyThirdPartyFiveHour
                | AgyThirdPartyWeekly
                | AgyArgon => {}
            }
        }
        all
    }

    fn copilot_items() -> Vec<CopilotItem> {
        use CopilotItem::*;
        let all = vec![Premium, Completions, Chat];
        for item in &all {
            match item {
                Premium | Completions | Chat => {}
            }
        }
        all
    }

    fn line_subjects() -> Vec<QuotaLineSubject> {
        use QuotaLineSubject::*;
        let all = vec![
            Tier {
                group: TierGroup::FiveHour,
                tier: "a".to_string(),
            },
            Copilot {
                item: CopilotItem::Premium,
            },
            Plan {
                plan_name: Some("a".to_string()),
            },
            Credits,
            CreditExpiry,
            CreditsBalance,
            ExtraUsage,
        ];
        for subject in &all {
            match subject {
                Tier { .. }
                | Copilot { .. }
                | Plan { .. }
                | Credits
                | CreditExpiry
                | CreditsBalance
                | ExtraUsage => {}
            }
        }
        all
    }

    fn line_values() -> Vec<QuotaLineValue> {
        use QuotaLineValue::*;
        let all = vec![
            Percent {
                used_percent: 25.0,
                left_percent: 75.0,
                used: Some(25.0),
                remaining: Some(75.0),
                total: Some(100.0),
                unit: Some("a".to_string()),
            },
            Balance {
                remaining: 1.5,
                unit: Some("a".to_string()),
            },
            Used {
                used: 1.5,
                limit: Some(10.0),
                unit: Some("a".to_string()),
            },
            Unlimited { used: Some(1.5) },
            NotIncluded,
            Expired,
            Expiring {
                amount: 1.5,
                expires_at: Some(1),
            },
        ];
        for value in &all {
            match value {
                Percent { .. }
                | Balance { .. }
                | Used { .. }
                | Unlimited { .. }
                | NotIncluded
                | Expired
                | Expiring { .. } => {}
            }
        }
        all
    }

    /// 展示模型序列化出来的样子：每种行主体、每种行数值各一行（字段都填上），加一份
    /// `get_quota_view` 的完整结果（带失败）。前端按这些样本核对手抄类型的字段名。
    pub(super) fn view_samples() -> Value {
        use crate::commands::QuotaCardView;
        use crate::services::quota::{
            QuotaPresentation, QuotaSourceKey, QuotaSourceSummary, QuotaViewFailure, QuotaViewLine,
        };

        let line = |subject: QuotaLineSubject, value: QuotaLineValue| QuotaViewLine {
            subject,
            value,
            resets_at: Some("2027-01-01T00:00:00Z".to_string()),
            almost_out: false,
            used_up: false,
            group_worst: true,
        };
        let subjects = line_subjects();
        let values = line_values();
        let mut lines: Vec<QuotaViewLine> = subjects
            .iter()
            .map(|subject| line(subject.clone(), values[0].clone()))
            .collect();
        lines.extend(
            values
                .iter()
                .skip(1)
                .map(|value| line(subjects[0].clone(), value.clone())),
        );
        let card = QuotaCardView {
            source: QuotaSourceSummary {
                app: "claude".to_string(),
                provider_id: "a".to_string(),
                key: Some(QuotaSourceKey::account(QuotaAccountService::Claude, "a")),
                display_kind: "claudeAccount".to_string(),
                official_api: true,
            },
            view: Some(QuotaPresentation {
                status: QuotaViewStatus::Lines,
                shape: QuotaShape::Subscription,
                lines: lines.clone(),
                failure: Some(QuotaViewFailure {
                    kind: QuotaFailureKind::Transient,
                    message: Some("a".to_string()),
                }),
                plan_name: Some("a".to_string()),
                reset_credits: Some(1),
                queried_at: Some(1),
                last_success_at: Some(1),
                last_attempt_at: 2,
                stale: true,
            }),
        };
        json!({ "lines": lines, "cardView": card })
    }

    /// 各枚举序列化给前端的全部取值。
    pub(super) fn fixture() -> Value {
        let display_kinds: Vec<Value> = displays()
            .iter()
            .map(|display| serde_json::to_value(display).unwrap()["kind"].clone())
            .collect();
        let unresolved_reasons: Vec<Value> = unresolved_reasons()
            .iter()
            .map(|reason| serde_json::to_value(reason).unwrap()["reason"].clone())
            .collect();
        let kinds = |values: Vec<Value>| -> Vec<Value> {
            values.iter().map(|value| value["kind"].clone()).collect()
        };
        let line_subject_kinds = kinds(
            line_subjects()
                .iter()
                .map(|subject| serde_json::to_value(subject).unwrap())
                .collect(),
        );
        let line_value_kinds = kinds(
            line_values()
                .iter()
                .map(|value| serde_json::to_value(value).unwrap())
                .collect(),
        );
        json!({
            "displayKinds": display_kinds,
            "accountServices": account_services(),
            "failureKinds": failure_kinds(),
            "shapes": shapes(),
            "cardKinds": card_kinds(),
            "accountBindings": account_bindings(),
            "accountUnresolvedReasons": unresolved_reasons,
            "usageTemplates": usage_templates(),
            "viewStatuses": view_statuses(),
            "tierGroups": tier_groups(),
            "copilotItems": copilot_items(),
            "lineSubjectKinds": line_subject_kinds,
            "lineValueKinds": line_value_kinds,
        })
    }
}

#[test]
fn backend_constants_match_shared_fixture() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../tests/config/backendConstants.json");
    let coding_plan: Map<String, Value> = CODING_PLAN_URLS
        .iter()
        .map(|url| {
            let id = crate::services::coding_plan::detect_provider_id(url);
            (url.to_string(), json!(id))
        })
        .collect();
    let balance: Map<String, Value> = BALANCE_URLS
        .iter()
        .map(|url| {
            let id = crate::services::balance::detect_provider_id(url);
            (url.to_string(), json!(id))
        })
        .collect();
    let profile_scope: Map<String, Value> = AppType::all()
        .map(|app| {
            let scope = crate::services::profile::ProfileScope::for_app(&app);
            (app.as_str().to_string(), json!(scope.map(|s| s.as_str())))
        })
        .collect();
    let session_provider_label: Map<String, Value> = AppType::all()
        .map(|app| {
            let label = crate::services::usage_stats::session_provider_label(&app);
            (app.as_str().to_string(), json!(label))
        })
        .collect();
    let user_agent: Map<String, Value> = USER_AGENT_SAMPLES
        .iter()
        .map(|ua| {
            let valid = crate::provider::parse_custom_user_agent(Some(ua)).is_ok();
            (ua.to_string(), json!(valid))
        })
        .collect();
    let routing: Vec<Value> = routing_cards()
        .into_iter()
        .map(|(name, card)| {
            let provider: crate::provider::Provider = serde_json::from_value(card.clone()).unwrap();
            let by_app: Map<String, Value> = crate::tray::TRAY_APPS
                .iter()
                .map(|app| {
                    let needs = crate::tray::provider_needs_routing(app, &provider);
                    (app.as_str().to_string(), json!(needs))
                })
                .collect();
            json!({"name": name, "provider": card, "needsRouting": by_app})
        })
        .collect();
    let app_order: Vec<Value> = APP_ORDER_SAMPLES
        .iter()
        .map(|saved| {
            let saved: Vec<String> = saved.iter().map(|id| id.to_string()).collect();
            let ordered: Vec<String> = AppType::ordered(Some(&saved))
                .iter()
                .map(|app| app.as_str().to_string())
                .collect();
            json!({"saved": saved, "ordered": ordered})
        })
        .collect();
    let constants = json!({
        "copilotReasoningEfforts": crate::copilot_config::REASONING_EFFORTS,
        "codexReservedModelProviderIds": crate::codex_config::CODEX_RESERVED_MODEL_PROVIDER_IDS,
        "codexWireApis": {
            "chat": crate::codex_config::CHAT_WIRE_APIS,
            "anthropic": crate::codex_config::ANTHROPIC_WIRE_APIS,
        },
        "hermesProviderSource": {
            "field": crate::hermes_config::PROVIDER_SOURCE_FIELD,
            "customList": crate::hermes_config::PROVIDER_SOURCE_CUSTOM_LIST,
            "dict": crate::hermes_config::PROVIDER_SOURCE_DICT,
        },
        "codingPlanProviderByUrl": coding_plan,
        "balanceProviderByUrl": balance,
        "kimiMonthlyTiers": [
            crate::services::subscription::TIER_KIMI_MONTHLY_TOTAL,
            crate::services::subscription::TIER_KIMI_MONTHLY_CODE,
        ],
        "quotaWarnBelowPercent": crate::services::quota::WARN_BELOW_PERCENT,
        "quotaKeepLastGoodMs": crate::services::quota::KEEP_LAST_GOOD_MS,
        "exchangeRateCurrencies": crate::services::exchange_rates::TARGET_CURRENCIES,
        "customIcon": {
            "prefix": crate::services::provider::icon::CUSTOM_ICON_PREFIX,
            "maxLength": crate::services::provider::icon::MAX_CUSTOM_ICON_LENGTH,
            "maxDimension": crate::services::provider::icon::MAX_CUSTOM_ICON_DIMENSION,
        },
        "profileScopeByApp": profile_scope,
        "sessionProviderLabelByApp": session_provider_label,
        "userAgentValid": user_agent,
        "providerNeedsRouting": routing,
        "appOrder": app_order,
        "quotaEnums": quota_enums::fixture(),
        "quotaViewSamples": quota_enums::view_samples(),
    });
    let expected = serde_json::to_string_pretty(&constants).unwrap() + "\n";
    if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let actual = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        actual, expected,
        "tests/config/backendConstants.json is out of date; after an intended change, regenerate it with CC_SWITCH_UPDATE_GOLDEN=1 and update the frontend copy"
    );
}

/// 供应商卡片 → 后端算出的身份和额度来源，前端卡片测试用的夹具。
mod quota_sources {
    use crate::app_config::AppType;
    use crate::provider::Provider;
    use crate::provider_identity;
    use crate::services::quota::{self, QuotaRuntime};
    use serde_json::{json, Map, Value};
    use std::str::FromStr;

    /// 一张夹具卡：在哪些应用下解析，以及卡片本身（前端测试里的卡和它在身份、来源解析读
    /// 的那些字段上一致：id、category、settingsConfig、providerType、绑定账号、用量开关与
    /// 模板）。
    fn card(
        apps: &[&'static str],
        id: &str,
        category: Option<&str>,
        settings: Value,
        meta: Value,
    ) -> (Vec<&'static str>, Value) {
        let mut provider = json!({"id": id, "name": id, "settingsConfig": settings, "meta": meta});
        if let Some(category) = category {
            provider["category"] = json!(category);
        }
        (apps.to_vec(), provider)
    }

    fn binding(auth_provider: &str, account_id: &str) -> Value {
        json!({"source": "managed_account", "authProvider": auth_provider, "accountId": account_id})
    }

    fn script(enabled: bool, template: &str) -> Value {
        json!({"enabled": enabled, "language": "javascript", "code": "", "templateType": template})
    }

    /// 授权中心的状态：(夹具里的名字, 状态, 只在 Antigravity 下解析)。
    fn runtimes() -> Vec<(&'static str, QuotaRuntime, bool)> {
        let signed_out = |agy_can_switch| QuotaRuntime {
            codex_default_account: None,
            copilot_default_account: None,
            xai_default_account: None,
            copilot_cli_account: None,
            copilot_cli_login: None,
            agy_current_account: None,
            agy_can_switch,
        };
        vec![
            ("signedOut", signed_out(true), false),
            (
                "signedIn",
                QuotaRuntime {
                    codex_default_account: Some("cx-default".into()),
                    copilot_default_account: Some("gh-default".into()),
                    xai_default_account: Some("xai-default".into()),
                    copilot_cli_account: Some("gh-cli".into()),
                    copilot_cli_login: Some("octo".into()),
                    agy_current_account: Some("agy-active".into()),
                    agy_can_switch: true,
                },
                false,
            ),
            // 不能切 agy 登录的平台：绑了号的 Antigravity 官方卡也读 agy 当前登录
            ("signedOutNoAgySwitch", signed_out(false), true),
        ]
    }

    fn runtime_json(runtime: &QuotaRuntime) -> Value {
        json!({
            "codexDefaultAccount": runtime.codex_default_account,
            "copilotDefaultAccount": runtime.copilot_default_account,
            "xaiDefaultAccount": runtime.xai_default_account,
            "copilotCliAccount": runtime.copilot_cli_account,
            "copilotCliLogin": runtime.copilot_cli_login,
            "agyCurrentAccount": runtime.agy_current_account,
            "agyCanSwitch": runtime.agy_can_switch,
        })
    }

    /// 夹具卡片表。前端卡片测试用到的每一种卡都要在这里；另有几张覆盖测试里没单独画、
    /// 但规则上要守住的情形（各账号类型、Copilot 反代、授权中心里定不出账号时的回退）。
    fn cards() -> Vec<(Vec<&'static str>, Value)> {
        let relay = || json!({"env": {"ANTHROPIC_BASE_URL": "https://relay.example"}});
        let codebuddy = crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER;
        vec![
            // ── tests/components/ProviderCard.*.test.tsx 里的卡 ──
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "github_copilot"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "token_plan"}}),
            ),
            card(
                &["agy"],
                "agy-official",
                Some("official"),
                json!({"config": {}}),
                json!({}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("official"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "custom"}}),
            ),
            card(
                &["claude"],
                "cached-usage-provider",
                Some("official"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "claude-official",
                Some("official"),
                json!({"env": {}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["codex"],
                "codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["codex"],
                "legacy-api-key",
                Some("official"),
                json!({"auth": {"OPENAI_API_KEY": "sk-stored"}, "config": ""}),
                json!({}),
            ),
            card(
                &["codex"],
                "legacy-unbound",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth"}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth"}),
            ),
            card(
                &["codex"],
                "deepseek",
                None,
                json!({"auth": {"OPENAI_API_KEY": "sk-test"}, "config": "base_url = \"https://api.deepseek.com\""}),
                json!({}),
            ),
            card(
                &["agy"],
                "relay",
                None,
                json!({"config": {"model": {"name": "Gemini 3.1 Pro (High)"}}, "env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example.com"}, "gateway": {"defaultModel": "gemini-3.8-flash", "models": ["gemini-3.6-pro", "gemini-3.8-flash"]}}),
                json!({}),
            ),
            card(
                &["agy", "gemini"],
                "relay",
                None,
                json!({"config": {"model": {"name": "Gemini 3.1 Pro (High)"}}, "env": {"GEMINI_API_KEY": "k", "GOOGLE_GEMINI_BASE_URL": "https://relay.example.com"}}),
                json!({}),
            ),
            card(
                &["agy"],
                "relay",
                None,
                json!({"env": {"GEMINI_MODEL": "Gemini 3.8 Flash (Low)"}}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 12}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 12}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": ""}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["claude", "claude-desktop"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "account-long", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["agy"],
                "agy-official",
                Some("official"),
                json!({"config": {}}),
                json!({"authBinding": {"accountId": "agy-other", "authProvider": "agy_oauth", "source": "managed_account"}}),
            ),
            card(
                &["codex"],
                "managed-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "deleted-account", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["claude"],
                "managed-official",
                Some("third_party"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://chatgpt.com/backend-api/codex"}}),
                json!({"providerType": "codex_oauth", "authBinding": {"accountId": "deleted-account", "authProvider": "codex_oauth", "source": "managed_account"}}),
            ),
            card(
                &["agy"],
                "official",
                Some("official"),
                json!({"config": {}}),
                json!({"authBinding": {"accountId": "sub-b", "authProvider": "agy_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["claude"],
                "claude-work",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": {"accountId": "work:org", "authProvider": "claude_official", "source": "managed_account"}}),
            ),
            card(
                &["claude"],
                "claude-work",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": {"accountId": "work:org", "authProvider": "claude_official", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "official_subscription", "autoQueryInterval": 15}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": "", "templateType": "official_subscription"}}),
            ),
            card(
                &["grokbuild"],
                "grokbuild-official",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": {"accountId": "xai-1", "authProvider": "xai_oauth", "source": "managed_account"}, "usage_script": {"enabled": false, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "claude-official",
                Some("official"),
                json!({"env": {}}),
                json!({"usage_script": script(false, "official_subscription")}),
            ),
            // ── Copilot 反代卡：恒查，绑了号按绑定的号，没绑跟默认账号 ──
            card(
                &["claude", "codex"],
                "copilot-proxy",
                None,
                json!({}),
                json!({"providerType": "github_copilot"}),
            ),
            card(
                &["claude"],
                "copilot-proxy-bound",
                None,
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "gh-1")}),
            ),
            // ── Copilot CLI 官方卡：绑了号默认显示，没绑的打开后跟 CLI 当前登录 ──
            card(
                &["copilot"],
                "copilot-cli-bound",
                Some("official"),
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({"authBinding": binding("github_copilot", "gh-1")}),
            ),
            card(
                &["copilot"],
                "copilot-cli-unbound",
                Some("official"),
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({"usage_script": script(true, "custom")}),
            ),
            // ── xAI OAuth / Codex OAuth 卡：授权中心里没有账号时回退到按供应商存 ──
            card(
                &["claude", "codex"],
                "xai-oauth",
                Some("third_party"),
                relay(),
                json!({"providerType": "xai_oauth", "usage_script": script(true, "official_subscription")}),
            ),
            card(
                &["claude"],
                "xai-oauth-no-usage",
                Some("third_party"),
                relay(),
                json!({"providerType": "xai_oauth"}),
            ),
            card(
                &["claude"],
                "codex-oauth-with-template",
                Some("third_party"),
                relay(),
                json!({"providerType": "codex_oauth", "usage_script": script(true, "official_subscription")}),
            ),
            // ── WorkBuddy / CodeBuddy 官方登录卡 ──
            card(
                &["workbuddy"],
                "workbuddy-official",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("workbuddy_account", "wb-1")}),
            ),
            card(
                &["codebuddy"],
                "codebuddy-official",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "cb-1")}),
            ),
            // ── tests/components/ProviderCard.xaiAccount.test.tsx 里的 xAI OAuth 卡 ──
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth"}),
            ),
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1")}),
            ),
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "deleted-account")}),
            ),
            // 旧数据里用量模板是 github_copilot 的 xAI OAuth 卡：先认成 Copilot 卡
            card(
                &["claude"],
                "xai-grok",
                Some("third_party"),
                json!({"env": {}}),
                json!({"providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1"), "usage_script": script(true, "github_copilot")}),
            ),
            // 同一个测试里不是 xAI OAuth 的普通卡（Copilot 卡的测试在 Claude Desktop 下也用它）
            card(
                &["claude", "claude-desktop"],
                "plain",
                Some("custom"),
                json!({}),
                Value::Null,
            ),
            // ── tests/components/ProviderCard.copilotAccount.test.tsx 里的 Copilot 反代卡 ──
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot"}),
            ),
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "acc-1")}),
            ),
            card(
                &["claude-desktop"],
                "copilot-x",
                Some("custom"),
                json!({}),
                json!({"providerType": "github_copilot", "authBinding": binding("github_copilot", "deleted-account")}),
            ),
            // ── tests/components/ProviderCard.codebuddyOfficial.test.tsx 里的卡 ──
            card(
                &["codebuddy"],
                "codebuddy-official-1",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "1@www.codebuddy.cn")}),
            ),
            card(
                &["codebuddy"],
                "codebuddy-official-1",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "9@www.codebuddy.ai")}),
            ),
            card(
                &["codebuddy"],
                "glm-4.6",
                Some("custom"),
                json!({"id": "glm-4.6", "url": "https://example.com"}),
                Value::Null,
            ),
            // ── tests/components/UsageScriptModal.test.tsx 里的卡 ──
            card(
                &["claude"],
                "sub2api-site",
                None,
                json!({"env": {"ANTHROPIC_BASE_URL": "https://api.example.com", "ANTHROPIC_AUTH_TOKEN": "sk-test"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "claude-bound",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": binding("claude_official", "acct-1")}),
            ),
            card(
                &["grokbuild"],
                "grok-bound",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("xai_oauth", "xai-acct-1")}),
            ),
            card(
                &["claude"],
                "relay-official-template",
                Some("third_party"),
                relay(),
                json!({"usage_script": script(true, "official_subscription")}),
            ),
            card(
                &["claude"],
                "relay-official-template",
                Some("third_party"),
                relay(),
                json!({"usage_script": script(false, "official_subscription")}),
            ),
            // ── 类型或绑定已经是别的、用量模板还留着 Copilot 的旧卡：副标题写实际用的账号，
            //    额度仍是 Copilot 的（xAI OAuth 那张见上面 xai-grok）──
            card(
                &["claude"],
                "stale-copilot-codex-oauth",
                Some("third_party"),
                relay(),
                json!({"providerType": "codex_oauth", "authBinding": binding("codex_oauth", "cx-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["codex"],
                "stale-copilot-codex-official",
                Some("official"),
                json!({"auth": {}, "config": ""}),
                json!({"authBinding": binding("codex_oauth", "cx-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["claude"],
                "stale-copilot-claude-bound",
                Some("official"),
                json!({"env": {}}),
                json!({"authBinding": binding("claude_official", "acct-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["grokbuild"],
                "stale-copilot-grok-bound",
                Some("official"),
                json!({"config": ""}),
                json!({"authBinding": binding("xai_oauth", "xai-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["workbuddy"],
                "stale-copilot-workbuddy",
                Some("official"),
                json!({}),
                json!({"authBinding": binding("workbuddy_account", "wb-1"), "usage_script": script(true, "github_copilot")}),
            ),
            card(
                &["codebuddy"],
                "stale-copilot-codebuddy",
                Some("official"),
                json!({}),
                json!({"authBinding": binding(codebuddy, "cb-1"), "usage_script": script(true, "github_copilot")}),
            ),
            // ── tests/components/UsagePolling.test.tsx 里的脚本额度卡 ──
            card(
                &["claude", "opencode"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 1}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 0}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": ""}}),
            ),
            card(
                &["claude"],
                "usage-provider",
                Some("custom"),
                json!({"env": {"ANTHROPIC_BASE_URL": "https://example.com"}}),
                json!({"usage_script": {"enabled": false, "language": "javascript", "code": "", "autoQueryInterval": 1}}),
            ),
            // ── Kimi：官方账号卡（账号就是供应商 id）与第三方卡 ──
            card(
                &["kimi"],
                crate::kimi_config::OFFICIAL_PROVIDER_ID,
                Some("official"),
                json!({"provider": {"type": "kimi", "oauth": {"storage": "file", "key": "oauth/kimi-code"}}}),
                json!({}),
            ),
            card(
                &["kimi"],
                "kimi-relay",
                None,
                json!({"provider": {"type": "openai", "base_url": "https://relay.example", "api_key": "sk"}}),
                json!({"usage_script": script(true, "balance")}),
            ),
            // ── 「是不是官方卡」两边容易判岔的卡：没写 category，按配置认 ──
            card(
                &["claude"],
                "claude-no-category",
                None,
                json!({"env": {}}),
                json!({}),
            ),
            card(
                &["claude"],
                "claude-blank-base-url",
                None,
                json!({"env": {"ANTHROPIC_BASE_URL": "  "}}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-no-category",
                None,
                json!({"auth": {"OPENAI_API_KEY": ""}, "config": ""}),
                json!({}),
            ),
            card(
                &["codex"],
                "codex-bearer-token",
                None,
                json!({"auth": {}, "config": "model_provider = \"x\"\n[model_providers.x]\nbase_url = \"https://x.example/v1\"\nexperimental_bearer_token = \"tok\"\n"}),
                json!({}),
            ),
            card(
                &["gemini", "agy"],
                "google-login",
                None,
                json!({"env": {}}),
                json!({}),
            ),
            card(
                &["gemini", "agy"],
                "google-api-key",
                None,
                json!({"env": {"GEMINI_API_KEY": "k"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-no-category",
                None,
                json!({"env": {"COPILOT_MODEL": "gpt-5"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-byok",
                None,
                json!({"provider": {"type": "openai", "baseUrl": "https://relay.example"}}),
                json!({}),
            ),
            card(
                &["copilot"],
                "copilot-legacy-byok",
                None,
                json!({"env": {"COPILOT_PROVIDER_BASE_URL": "https://relay.example"}}),
                json!({}),
            ),
            card(
                &["grokbuild", "opencode", "claude-desktop"],
                "no-category-elsewhere",
                None,
                json!({}),
                json!({}),
            ),
            // ── 第三方余额：按供应商存，多套餐可展开 ──
            card(
                &["claude"],
                "relay-balance",
                Some("third_party"),
                relay(),
                json!({"usage_script": {"enabled": true, "language": "javascript", "code": "", "templateType": "balance", "autoQueryInterval": 30}}),
            ),
        ]
    }

    /// 前端卡片测试从 `tests/config/quotaSources.json` 取每张卡的身份和额度来源（和
    /// `get_provider_cards` 下发的是同一份计算）；确认改动后用
    /// `CC_SWITCH_UPDATE_GOLDEN=1 cargo test quota_sources_match_shared_fixture` 重新生成。
    #[test]
    fn quota_sources_match_shared_fixture() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/config/quotaSources.json");
        let runtimes = runtimes();
        let cards: Vec<Value> = cards()
            .into_iter()
            .map(|(apps, card)| {
                let provider: Provider =
                    serde_json::from_value(card.clone()).expect("fixture card is a provider");
                let resolved: Map<String, Value> = apps
                    .into_iter()
                    .map(|app| {
                        let app_type = AppType::from_str(app).expect("fixture app");
                        let by_runtime: Map<String, Value> = runtimes
                            .iter()
                            .filter(|(_, _, agy_only)| !agy_only || app_type == AppType::Agy)
                            .map(|(name, runtime, _)| {
                                let identity =
                                    provider_identity::identify(&app_type, &provider, runtime);
                                let source =
                                    quota::resolve_identified(&app_type, &provider, &identity);
                                let test_source =
                                    quota::resolve_as_enabled(&app_type, &provider, runtime);
                                let resolved = json!({
                                    "identity": identity,
                                    "quotaSource": source,
                                    "quotaTestSource": test_source,
                                });
                                (name.to_string(), resolved)
                            })
                            .collect();
                        (app.to_string(), Value::Object(by_runtime))
                    })
                    .collect();
                json!({"provider": card, "resolved": resolved})
            })
            .collect();
        let runtimes: Map<String, Value> = runtimes
            .iter()
            .map(|(name, runtime, _)| (name.to_string(), runtime_json(runtime)))
            .collect();
        // 一张卡一行：这份夹具是机器生成、机器读的，逐字段展开有八千多行，改一条规则就是
        // 上百行的差异；一行一张卡时差异正好是受影响的那几张卡
        let card_lines: Vec<String> = cards
            .iter()
            .map(|card| format!("    {}", serde_json::to_string(card).unwrap()))
            .collect();
        let expected = format!(
            "{{\n  \"runtimes\": {},\n  \"cards\": [\n{}\n  ]\n}}\n",
            serde_json::to_string(&Value::Object(runtimes)).unwrap(),
            card_lines.join(",\n")
        );
        if std::env::var_os("CC_SWITCH_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            actual, expected,
            "tests/config/quotaSources.json is out of date; after an intended change, regenerate it with CC_SWITCH_UPDATE_GOLDEN=1"
        );
    }
}
