use super::*;
use crate::services::codebuddy_account::CodebuddyQuota;
use crate::services::quota::{QuotaAccountService, QuotaFetchError, KEEP_LAST_GOOD_MS};
use crate::services::subscription::{
    CredentialStatus, ExtraUsage, QuotaTier, ResetCredits, TIER_FIVE_HOUR, TIER_MONTHLY,
    TIER_SEVEN_DAY, TIER_SEVEN_DAY_FABLE, TIER_SEVEN_DAY_OPUS, TIER_SEVEN_DAY_SONNET,
    TIER_THIRTY_DAY,
};
use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};
use serde_json::json;

fn tier(name: &str, utilization: f64) -> QuotaTier {
    QuotaTier {
        name: name.to_string(),
        utilization,
        resets_at: None,
        used_value_usd: None,
        max_value_usd: None,
    }
}

fn subscription(tiers: Vec<QuotaTier>) -> SubscriptionQuota {
    let mut quota = SubscriptionQuota::not_found("claude");
    quota.credential_status = CredentialStatus::Valid;
    quota.success = true;
    quota.tiers = tiers;
    quota.queried_at = Some(1_000);
    quota
}

fn usage(plan_name: Option<&str>) -> UsageData {
    UsageData {
        plan_name: plan_name.map(str::to_string),
        extra: None,
        is_valid: Some(true),
        invalid_message: None,
        total: None,
        used: None,
        remaining: None,
        unit: None,
    }
}

fn script(data: Vec<UsageData>) -> UsageResult {
    UsageResult {
        failure_kind: None,
        success: true,
        data: Some(data),
        error: None,
    }
}

fn key() -> QuotaSourceKey {
    QuotaSourceKey::provider(AppType::Claude, "card")
}

/// 放进仓库再按键读出来：失败类别、时间戳都是仓库条目上记的那份。
fn shown(raw: impl Into<QuotaRaw>) -> QuotaPresentation {
    let store = QuotaStore::new();
    store.seed(key(), raw);
    view_for_key(&store, &key()).expect("seeded entry")
}

/// 每行的 (这一行是什么, 取整后的剩余, 是不是组里用得最多的)。
fn summary(view: &QuotaPresentation) -> Vec<(String, f64, bool)> {
    view.lines
        .iter()
        .map(|line| {
            let subject = match &line.subject {
                QuotaLineSubject::Tier { tier, .. } => tier.clone(),
                other => serde_json::to_value(other).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            };
            (subject, line.left_rank(), line.group_worst)
        })
        .collect()
}

#[test]
fn tiers_are_ordered_by_group_and_the_most_used_of_each_group_is_marked() {
    let view = shown(subscription(vec![
        tier(TIER_SEVEN_DAY_FABLE, 30.0),
        tier(TIER_SEVEN_DAY_OPUS, 20.0),
        tier(TIER_SEVEN_DAY_SONNET, 95.0),
        tier(TIER_FIVE_HOUR, 12.4),
        tier("one_hour", 80.0),
    ]));
    assert_eq!(view.status, QuotaViewStatus::Lines);
    assert_eq!(view.shape, QuotaShape::Subscription);
    assert_eq!(
        summary(&view),
        [
            (TIER_FIVE_HOUR.to_string(), 88.0, true),
            (TIER_SEVEN_DAY_OPUS.to_string(), 80.0, false),
            (TIER_SEVEN_DAY_SONNET.to_string(), 5.0, true),
            (TIER_SEVEN_DAY_FABLE.to_string(), 70.0, true),
        ],
        "不认识的档名不画；每周的几个别名是一组，Fable 单列"
    );
    let sonnet = &view.lines[2];
    assert_eq!(
        sonnet.subject,
        QuotaLineSubject::Tier {
            group: TierGroup::Weekly,
            tier: TIER_SEVEN_DAY_SONNET.to_string()
        }
    );
    assert!(sonnet.almost_out && !sonnet.used_up);
    assert!(!view.stale && view.failure.is_none());
    assert_eq!(view.queried_at, Some(1_000));
}

/// 同组里并列最高时取后一个（月窗口和 30 天窗口并列时写的是后一个的档名和重置时间）。
#[test]
fn ties_within_a_group_go_to_the_later_tier() {
    let view = shown(subscription(vec![
        tier(TIER_MONTHLY, 40.0),
        tier(TIER_THIRTY_DAY, 40.0),
    ]));
    assert_eq!(
        summary(&view),
        [
            (TIER_MONTHLY.to_string(), 60.0, false),
            (TIER_THIRTY_DAY.to_string(), 60.0, true),
        ]
    );
}

#[test]
fn left_is_rounded_and_never_negative_and_used_up_is_not_almost_out() {
    assert_eq!(left_percent(15.4), 85.0);
    assert_eq!(left_percent(99.6), 0.0);
    assert_eq!(left_percent(130.0), 0.0);
    let view = shown(subscription(vec![
        tier(TIER_FIVE_HOUR, 100.0),
        tier(TIER_SEVEN_DAY, 85.0),
    ]));
    let flags: Vec<(bool, bool)> = view
        .lines
        .iter()
        .map(|line| (line.almost_out, line.used_up))
        .collect();
    assert_eq!(flags, [(false, true), (true, false)]);
    assert_eq!(worst_left([]), f64::INFINITY);
    assert!(is_almost_out(19.0) && !is_almost_out(20.0) && !is_almost_out(0.0));
}

/// 订阅额度的附带项：套餐名、重置次数、Credits 余额、额外用量。一档都没有时整块不显示。
#[test]
fn subscription_extras_follow_the_tiers() {
    let mut quota = subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]);
    quota.plan_name = Some(" Pro 200 ".to_string());
    quota.credits_balance = Some(12.5);
    quota.reset_credits = Some(ResetCredits {
        expires_at: vec![Some("2027-01-01T00:00:00Z".to_string()), None],
    });
    quota.extra_usage = Some(ExtraUsage {
        is_enabled: true,
        monthly_limit: Some(50.0),
        used_credits: Some(3.2),
        utilization: None,
        currency: Some("USD".to_string()),
    });
    let view = shown(quota.clone());
    assert_eq!(view.plan_name.as_deref(), Some("Pro 200"));
    assert_eq!(view.reset_credits, Some(2));
    assert_eq!(
        view.lines[1],
        QuotaViewLine {
            subject: QuotaLineSubject::CreditsBalance,
            value: QuotaLineValue::Balance {
                remaining: 12.5,
                unit: None
            },
            resets_at: None,
            almost_out: false,
            used_up: false,
            group_worst: true,
        }
    );
    assert_eq!(
        view.lines[2].value,
        QuotaLineValue::Used {
            used: 3.2,
            limit: Some(50.0),
            unit: Some("USD".to_string())
        }
    );

    quota.tiers = vec![tier("one_hour", 10.0)];
    let empty = shown(quota);
    assert_eq!(empty.status, QuotaViewStatus::Hidden);
    assert!(empty.lines.is_empty());
    assert_eq!(empty.reset_credits, None);
}

/// 脚本结果：扁平化的档位恢复成档位行（带 `extra` 里的重置时间），其余一条一行——余额、
/// 只有已用、套餐过期、Copilot 用量模板的 Credits。
#[test]
fn script_results_become_tier_and_plan_lines() {
    let resets = "2027-01-01T00:00:00+00:00";
    let flattened = UsageData {
        total: Some(100.0),
        used: Some(25.0),
        remaining: Some(75.0),
        extra: Some(json!({ "resetsAt": resets }).to_string()),
        ..usage(Some(TIER_FIVE_HOUR))
    };
    let balance = UsageData {
        remaining: Some(82.1),
        unit: Some(" CNY ".to_string()),
        ..usage(Some("Main"))
    };
    let overdrawn = UsageData {
        remaining: Some(-3.0),
        ..usage(None)
    };
    let used_only = UsageData {
        used: Some(3.2),
        total: Some(-1.0),
        unit: Some("USD".to_string()),
        ..usage(None)
    };
    let expired = UsageData {
        is_valid: Some(false),
        remaining: Some(5.0),
        ..usage(Some("Old"))
    };
    let copilot = UsageData {
        total: Some(300.0),
        remaining: Some(30.0),
        unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
        ..usage(Some("copilot_pro"))
    };
    let copilot_free = UsageData {
        total: Some(0.0),
        remaining: Some(0.0),
        unit: Some(COPILOT_UNIT_PREMIUM.to_string()),
        ..usage(Some("copilot_free"))
    };
    let view = shown(script(vec![
        balance,
        flattened,
        overdrawn,
        used_only,
        expired,
        copilot,
        copilot_free,
    ]));
    assert_eq!(view.shape, QuotaShape::Script);
    let plan = |name: Option<&str>| QuotaLineSubject::Plan {
        plan_name: name.map(str::to_string),
    };
    assert_eq!(view.lines.len(), 6, "Free 计划不含 Credits 的那条不画");
    // 档位在前
    assert_eq!(view.lines[0].resets_at.as_deref(), Some(resets));
    assert_eq!(view.lines[0].left_rank(), 75.0);
    assert_eq!(view.lines[1].subject, plan(Some("Main")));
    assert_eq!(
        view.lines[1].value,
        QuotaLineValue::Balance {
            remaining: 82.1,
            unit: Some("CNY".to_string())
        }
    );
    // 余额没有比例：没用完不算快用完，用完（含欠费）才算用完
    assert!(!view.lines[1].almost_out && !view.lines[1].used_up);
    assert_eq!(view.lines[1].left_rank(), f64::INFINITY);
    assert!(view.lines[2].used_up);
    assert_eq!(view.lines[2].left_rank(), 0.0);
    assert_eq!(
        view.lines[3].value,
        QuotaLineValue::Used {
            used: 3.2,
            limit: None,
            unit: Some("USD".to_string())
        }
    );
    assert_eq!(view.lines[4].subject, plan(Some("Old")));
    assert_eq!(view.lines[4].value, QuotaLineValue::Expired);
    assert!(!view.lines[4].used_up && view.lines[4].left_rank() < 0.0);
    assert_eq!(
        view.lines[5].subject,
        QuotaLineSubject::Copilot {
            item: CopilotItem::Premium
        }
    );
    assert!(view.lines[5].almost_out);
    assert_eq!(
        view.queried_at, view.last_success_at,
        "脚本结果不记查询时间"
    );
}

/// Copilot 账号的原始用量：三项各一行，共用重置日期；不限量的不出行，计划不含的写「不含」。
#[test]
fn copilot_usage_lists_the_three_items() {
    let detail = |entitlement: i64, remaining: i64, unlimited: bool, has_quota: Option<bool>| {
        json!({
            "entitlement": entitlement, "remaining": remaining, "percent_remaining": 0.0,
            "unlimited": unlimited, "has_quota": has_quota,
        })
    };
    let quota = |sku: &str, plan: &str, premium, completions, chat| {
        CopilotQuota::fetched(
            serde_json::from_value(json!({
                "copilot_plan": plan,
                "access_type_sku": sku,
                "quota_reset_date": "2026-12-01",
                "quota_snapshots": {
                    "premium_interactions": premium, "completions": completions, "chat": chat,
                },
            }))
            .expect("usage fixture"),
        )
    };
    let unlimited = || detail(0, 0, true, None);

    let pro = shown(quota(
        "monthly_subscriber_quota",
        "individual",
        detail(300, 30, false, Some(true)),
        unlimited(),
        unlimited(),
    ));
    assert_eq!(pro.plan_name.as_deref(), Some("Pro"));
    assert_eq!(pro.lines.len(), 1);
    assert_eq!(
        pro.lines[0].value,
        QuotaLineValue::Percent {
            used_percent: 90.0,
            left_percent: 10.0,
            used: Some(270.0),
            remaining: Some(30.0),
            total: Some(300.0),
            unit: None,
        }
    );
    assert_eq!(pro.lines[0].resets_at.as_deref(), Some("2026-12-01"));
    assert!(pro.lines[0].almost_out);

    let free = shown(quota(
        "free_limited_copilot",
        "individual",
        detail(0, 0, false, Some(false)),
        detail(2000, 500, false, Some(true)),
        detail(50, 50, false, Some(true)),
    ));
    assert_eq!(free.plan_name.as_deref(), Some("Free"));
    let items: Vec<_> = free
        .lines
        .iter()
        .map(|line| (line.subject.clone(), line.left_rank()))
        .collect();
    let subject = |item| QuotaLineSubject::Copilot { item };
    assert_eq!(
        items,
        [
            (subject(CopilotItem::Premium), f64::INFINITY),
            (subject(CopilotItem::Completions), 25.0),
            (subject(CopilotItem::Chat), 100.0),
        ]
    );
    assert_eq!(free.lines[0].value, QuotaLineValue::NotIncluded);

    // 旧响应没有 has_quota：总额 0 的 Credits 不出行，一行都没有就不显示
    let none = shown(quota(
        "",
        "business",
        detail(0, 0, false, None),
        unlimited(),
        unlimited(),
    ));
    assert_eq!(none.status, QuotaViewStatus::Hidden);
    assert_eq!(none.plan_name.as_deref(), Some("Business"));
}

/// CodeBuddy / WorkBuddy 的套餐积分：积分一行，加还没到期的各笔；不限量的只知道已用。
#[test]
fn buddy_credits_and_their_expiries() {
    let now = now_millis();
    let day = 24 * 3600 * 1000;
    let snapshot = |unlimited: bool| {
        json!({
            "planName": "体验版", "total": 1000.0, "remaining": 150.0, "used": 850.0,
            "unlimited": unlimited, "queriedAt": 5_000,
            "expiries": [
                { "credits": 20.0, "expiresAt": now - day },
                { "credits": 100.0, "expiresAt": now + day },
                { "credits": 30.0, "expiresAt": null },
            ],
        })
    };
    let workbuddy = |unlimited: bool, unavailable: Option<QuotaUnavailable>| {
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(serde_json::from_value(snapshot(unlimited)).expect("snapshot")),
            current: unavailable.is_none(),
            unavailable,
            error: None,
        })
    };

    let fresh = shown(workbuddy(false, None));
    assert_eq!(fresh.status, QuotaViewStatus::Lines);
    assert_eq!(fresh.shape, QuotaShape::Workbuddy);
    assert_eq!(fresh.plan_name.as_deref(), Some("体验版"));
    assert_eq!(fresh.queried_at, Some(5_000));
    assert!(!fresh.stale);
    assert_eq!(fresh.lines.len(), 3, "过了到期时间的那笔不再算");
    assert_eq!(fresh.lines[0].subject, QuotaLineSubject::Credits);
    assert_eq!(
        fresh.lines[0].value,
        QuotaLineValue::Percent {
            used_percent: 85.0,
            left_percent: 15.0,
            used: Some(850.0),
            remaining: Some(150.0),
            total: Some(1000.0),
            unit: None,
        }
    );
    assert!(fresh.lines[0].almost_out);
    assert_eq!(
        fresh.lines[1].value,
        QuotaLineValue::Expiring {
            amount: 100.0,
            expires_at: Some(now + day)
        }
    );
    assert_eq!(
        fresh.lines[2].value,
        QuotaLineValue::Expiring {
            amount: 30.0,
            expires_at: None
        }
    );

    // 这个号现在查不了：画的是上一次查到的，带着原因
    let last_known = shown(workbuddy(false, Some(QuotaUnavailable::NotCurrent)));
    assert_eq!(last_known.status, QuotaViewStatus::Lines);
    assert!(last_known.stale);
    assert_eq!(
        last_known.failure.map(|failure| failure.kind),
        Some(QuotaFailureKind::Unavailable)
    );

    let unlimited = shown(workbuddy(true, None));
    assert_eq!(
        unlimited.lines[0].value,
        QuotaLineValue::Unlimited { used: Some(850.0) }
    );

    // 从没查到过
    let never = shown(QuotaRaw::Workbuddy(WorkBuddyQuota {
        snapshot: None,
        current: false,
        unavailable: Some(QuotaUnavailable::NotCurrent),
        error: None,
    }));
    assert_eq!(never.status, QuotaViewStatus::Failed);
    assert_eq!(
        never.failure.map(|failure| failure.kind),
        Some(QuotaFailureKind::Unavailable)
    );

    let mut codebuddy = CodebuddyQuota::failed(CredentialStatus::Valid, "");
    codebuddy.success = true;
    codebuddy.error = None;
    codebuddy.total = 0.0;
    codebuddy.remaining = 0.0;
    let empty = shown(codebuddy.clone());
    assert_eq!(empty.shape, QuotaShape::Codebuddy);
    assert_eq!(empty.lines.len(), 1);
    assert!(empty.lines[0].used_up && !empty.lines[0].almost_out);

    // 快用完 / 已用完和别的行同一条规则，看取整后的剩余百分比：19.6% 写出来是「剩余 20%」，
    // 不算快用完；0.4% 写出来是 0%，算用完
    for (remaining, left, almost_out, used_up) in [
        (196.0, 20.0, false, false),
        (194.0, 19.0, true, false),
        (4.0, 0.0, false, true),
    ] {
        codebuddy.total = 1000.0;
        codebuddy.remaining = remaining;
        let line = &shown(codebuddy.clone()).lines[0];
        assert_eq!(
            (line.left_rank(), line.almost_out, line.used_up),
            (left, almost_out, used_up),
            "{remaining}"
        );
        assert_eq!(line.almost_out, is_almost_out(line.left_rank()));
    }
}

/// 失败怎么画：没登录不显示；登录过期、令牌待刷新、配置错误带着类别和报错原文；瞬时失败
/// 后上一次成功的结果在展示窗口内照常画并标 `stale`，过了窗口、或从没成功过按失败。
#[test]
fn failures_carry_their_kind_and_transient_ones_keep_the_last_good_lines() {
    let failed = |status: CredentialStatus| {
        shown(SubscriptionQuota::error(
            "claude",
            status,
            "boom".to_string(),
        ))
    };
    let kind = |view: &QuotaPresentation| view.failure.as_ref().map(|failure| failure.kind);

    let hidden = failed(CredentialStatus::NotFound);
    assert_eq!(hidden.status, QuotaViewStatus::Hidden);
    assert_eq!(kind(&hidden), Some(QuotaFailureKind::NoCredentials));

    for (status, expected) in [
        (CredentialStatus::Expired, QuotaFailureKind::LoginExpired),
        (
            CredentialStatus::RefreshPending,
            QuotaFailureKind::TokenRefreshPending,
        ),
        (CredentialStatus::Valid, QuotaFailureKind::ConfigError),
    ] {
        let view = failed(status);
        assert_eq!(view.status, QuotaViewStatus::Failed);
        assert_eq!(kind(&view), Some(expected));
        assert_eq!(
            view.failure.and_then(|failure| failure.message).as_deref(),
            Some("boom")
        );
        assert!(view.lines.is_empty() && view.queried_at.is_none() && !view.stale);
    }

    // 从没成功过的瞬时失败
    let store = QuotaStore::new();
    store.seed_error(key(), "timed out");
    let never = view_for_key(&store, &key()).unwrap();
    assert_eq!(never.status, QuotaViewStatus::Failed);
    assert_eq!(kind(&never), Some(QuotaFailureKind::Transient));
    assert_eq!(never.last_success_at, None);

    // 成功之后的瞬时失败：照常画上一次的，标 stale；过了展示窗口按失败
    let store = QuotaStore::new();
    store.seed(key(), script(vec![usage(None)]));
    store.seed(
        key(),
        script(vec![UsageData {
            remaining: Some(5.0),
            ..usage(None)
        }]),
    );
    store.seed_error(key(), "timed out");
    let (kept, expired) = store
        .with_entry(&key(), |entry| {
            let at = entry.last_success_at().expect("succeeded once");
            (
                QuotaPresentation::of_entry(entry, at + 1),
                QuotaPresentation::of_entry(entry, at + KEEP_LAST_GOOD_MS),
            )
        })
        .unwrap();
    assert_eq!(kept.status, QuotaViewStatus::Lines);
    assert!(kept.stale);
    assert_eq!(kind(&kept), Some(QuotaFailureKind::Transient));
    assert_eq!(kept.failure.as_ref().unwrap().message, None);
    assert_eq!(kept.lines.len(), 1);
    assert_eq!(expired.status, QuotaViewStatus::Failed);
    assert!(expired.lines.is_empty() && !expired.stale);

    // 画着上一次成功的结果时，失败原因里不带那份成功结果自己的凭据说明
    let store = QuotaStore::new();
    let mut good = subscription(vec![tier(TIER_FIVE_HOUR, 10.0)]);
    good.credential_message = Some("token expires in 3 days".to_string());
    store.seed(key(), good.clone());
    assert!(view_for_key(&store, &key()).unwrap().failure.is_none());
    store.seed_error(key(), "timed out");
    let stale = view_for_key(&store, &key()).unwrap();
    assert!(stale.stale);
    assert_eq!(
        stale.failure,
        Some(QuotaViewFailure {
            kind: QuotaFailureKind::Transient,
            message: None
        })
    );
    // 「现在查不了、给的是上次查到的」同样是一份成功的数据
    let store = QuotaStore::new();
    store.seed(key(), good.unavailable());
    let last_known = view_for_key(&store, &key()).unwrap();
    assert!(last_known.stale);
    assert_eq!(last_known.failure.unwrap().message, None);
    // WorkBuddy 把上一次的数据和这次的报错放在一个结果里：报错照给
    let store = QuotaStore::new();
    store.seed(
        key(),
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(
                serde_json::from_value(json!({
                    "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
                }))
                .expect("snapshot"),
            ),
            current: true,
            unavailable: Some(QuotaUnavailable::Failed),
            error: Some("ipc refused".to_string()),
        }),
    );
    let workbuddy = view_for_key(&store, &key()).unwrap();
    assert_eq!(
        workbuddy
            .failure
            .and_then(|failure| failure.message)
            .as_deref(),
        Some("ipc refused")
    );

    // 没登录之后断网：还是「没登录」，不显示
    let store = QuotaStore::new();
    store.seed_fetch_error(key(), &QuotaFetchError::no_credentials("no account"));
    store.seed_error(key(), "Network error");
    assert_eq!(
        view_for_key(&store, &key()).unwrap().status,
        QuotaViewStatus::Hidden
    );
}

/// 按卡片读：键由来源解析给出，只读这张卡自己的键（#7267）——绑了账号的卡读不到自己的键
/// 时，客户端登录、供应商脚本、别的号留下的快照都不拿来顶替；不查额度的卡没有展示模型。
#[test]
fn a_card_reads_only_its_own_key() {
    let bound: Provider = serde_json::from_value(json!({
        "id": "managed-codex",
        "name": "Managed Codex",
        "settingsConfig": { "auth": {}, "config": "" },
        "category": "official",
        "meta": { "authBinding": {
            "source": "managed_account", "authProvider": "codex_oauth", "accountId": "acct-1",
        } },
    }))
    .expect("provider fixture");
    let runtime = QuotaRuntime::default();
    let store = QuotaStore::new();
    let read = |store: &QuotaStore| view_for_card(&AppType::Codex, &bound, &runtime, store);
    let good = || subscription(vec![tier(TIER_FIVE_HOUR, 25.0)]);

    store.seed(QuotaSourceKey::client_login(AppType::Codex), good());
    store.seed(
        QuotaSourceKey::provider(AppType::Codex, "managed-codex"),
        script(vec![usage(None)]),
    );
    store.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct-2"),
        good(),
    );
    assert_eq!(read(&store), None);

    store.seed(
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct-1"),
        good(),
    );
    let view = read(&store).expect("its own key");
    assert_eq!(summary(&view), [(TIER_FIVE_HOUR.to_string(), 75.0, true)]);

    let plain: Provider = serde_json::from_value(json!({
        "id": "relay",
        "name": "Relay",
        "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
    }))
    .expect("provider fixture");
    store.seed(QuotaSourceKey::provider(AppType::Claude, "relay"), good());
    assert_eq!(
        view_for_card(&AppType::Claude, &plain, &runtime, &store),
        None
    );
}

/// 下发给界面的 JSON：camelCase，行的主体和数值都带 `kind`。
#[test]
fn the_model_serializes_camel_case_with_tagged_lines() {
    let mut quota = subscription(vec![tier(TIER_THIRTY_DAY, 85.0)]);
    quota.tiers[0].resets_at = Some("2027-01-01T00:00:00Z".to_string());
    let mut value = serde_json::to_value(shown(quota)).unwrap();
    for stamp in ["lastSuccessAt", "lastAttemptAt"] {
        assert!(value[stamp].is_i64(), "{stamp}");
        value[stamp] = json!(0);
    }
    assert_eq!(
        value,
        json!({
            "status": "lines",
            "shape": "subscription",
            "lines": [{
                "subject": { "kind": "tier", "group": "monthly", "tier": "30_day" },
                "value": {
                    "kind": "percent", "usedPercent": 85.0, "leftPercent": 15.0,
                    "used": null, "remaining": null, "total": null, "unit": null,
                },
                "resetsAt": "2027-01-01T00:00:00Z",
                "almostOut": true,
                "usedUp": false,
                "groupWorst": true,
            }],
            "failure": null,
            "planName": null,
            "resetCredits": null,
            "queriedAt": 1_000,
            "lastSuccessAt": 0,
            "lastAttemptAt": 0,
            "stale": false,
        })
    );
}
