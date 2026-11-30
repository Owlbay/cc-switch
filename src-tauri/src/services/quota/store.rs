//! 额度快照仓库本体：来源键 → 最近一次查询结果。

use std::collections::HashMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use super::key::QuotaSourceKey;
use crate::provider::UsageResult;
use crate::services::subscription::SubscriptionQuota;

/// 原始查询结果，现有类型原样保存。条目只活在仓库的 map 里，不为省这点体积再多一次堆分配。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum QuotaRaw {
    Subscription(SubscriptionQuota),
    Script(UsageResult),
}

/// 原始结果是哪种形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaShape {
    Subscription,
    Script,
}

impl QuotaRaw {
    pub fn success(&self) -> bool {
        match self {
            Self::Subscription(quota) => quota.success,
            Self::Script(result) => result.success,
        }
    }

    pub fn shape(&self) -> QuotaShape {
        match self {
            Self::Subscription(_) => QuotaShape::Subscription,
            Self::Script(_) => QuotaShape::Script,
        }
    }

    pub fn as_subscription(&self) -> Option<&SubscriptionQuota> {
        match self {
            Self::Subscription(quota) => Some(quota),
            Self::Script(_) => None,
        }
    }

    pub fn as_script(&self) -> Option<&UsageResult> {
        match self {
            Self::Script(result) => Some(result),
            Self::Subscription(_) => None,
        }
    }
}

impl From<SubscriptionQuota> for QuotaRaw {
    fn from(quota: SubscriptionQuota) -> Self {
        Self::Subscription(quota)
    }
}

impl From<UsageResult> for QuotaRaw {
    fn from(result: UsageResult) -> Self {
        Self::Script(result)
    }
}

/// 一次查询为什么没拿到额度。类别由后端取数处给出，不压扁成一个“失败”。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaFailureKind {
    /// 登录过期，需要重新登录
    LoginExpired,
    /// 令牌待刷新（客户端自己会刷）
    TokenRefreshPending,
    /// 未登录或读不到凭据：不显示额度
    NoCredentials,
    /// 配置错误
    ConfigError,
    /// 瞬时：网络错误、超时、5xx、429
    Transient,
    /// 这个号现在查不了，显示的是最近一次查到的值
    Unavailable,
}

/// 仓库里的一条快照。
#[derive(Debug, Clone)]
pub struct QuotaEntry {
    raw: QuotaRaw,
    last_success_at: Option<i64>,
    last_attempt_at: i64,
    failure: Option<QuotaFailureKind>,
}

impl QuotaEntry {
    pub fn raw(&self) -> &QuotaRaw {
        &self.raw
    }

    /// 最近一次成功结果的写入时间（毫秒时间戳）；这个键还没成功过为 `None`。
    pub fn last_success_at(&self) -> Option<i64> {
        self.last_success_at
    }

    /// 最近一次写入的时间（毫秒时间戳），不论成败。
    pub fn last_attempt_at(&self) -> i64 {
        self.last_attempt_at
    }

    pub fn failure(&self) -> Option<QuotaFailureKind> {
        self.failure
    }
}

/// 诊断用的快照摘要：不带原始结果（里面有报错文案、套餐、凭据提示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaEntrySummary {
    pub key: QuotaSourceKey,
    pub shape: QuotaShape,
    pub success: bool,
    pub last_success_at: Option<i64>,
    pub last_attempt_at: i64,
    pub failure: Option<QuotaFailureKind>,
}

#[derive(Default)]
pub struct QuotaStore {
    entries: RwLock<HashMap<QuotaSourceKey, QuotaEntry>>,
}

impl QuotaStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入一次查询结果。失败结果同样覆盖原始数据（托盘靠 `success=false` 把旧额度收掉），
    /// 只有成功才推进 `last_success_at`。
    pub fn put(&self, key: QuotaSourceKey, raw: impl Into<QuotaRaw>) {
        self.put_at(key, raw.into(), chrono::Utc::now().timestamp_millis());
    }

    fn put_at(&self, key: QuotaSourceKey, raw: QuotaRaw, now: i64) {
        let Ok(mut entries) = self.entries.write() else {
            return;
        };
        let last_success_at = if raw.success() {
            Some(now)
        } else {
            entries.get(&key).and_then(|entry| entry.last_success_at)
        };
        entries.insert(
            key,
            QuotaEntry {
                raw,
                last_success_at,
                last_attempt_at: now,
                failure: None,
            },
        );
    }

    /// 以借用形式暴露快照，避免托盘每次重建时深拷贝整条原始结果。
    pub fn with_entry<R>(
        &self,
        key: &QuotaSourceKey,
        f: impl FnOnce(&QuotaEntry) -> R,
    ) -> Option<R> {
        self.entries.read().ok().and_then(|r| r.get(key).map(f))
    }

    pub fn contains(&self, key: &QuotaSourceKey) -> bool {
        self.entries.read().is_ok_and(|r| r.contains_key(key))
    }

    pub fn invalidate(&self, key: &QuotaSourceKey) {
        // 热路径会对每个禁用脚本的 provider 在托盘重建时调用一次：先走读锁
        // `contains_key` 快速放行"本来就不在仓库里"的常见情况，避免无谓的写锁升级。
        if !self.contains(key) {
            return;
        }
        if let Ok(mut w) = self.entries.write() {
            w.remove(key);
        }
    }

    /// Drop all process-local quota snapshots after a database/provider restore.
    pub fn invalidate_all(&self) {
        if let Ok(mut entries) = self.entries.write() {
            entries.clear();
        }
    }

    /// 诊断用：列出每个键的形状、时间戳和成败，最近写入的在前。
    pub fn snapshot(&self) -> Vec<QuotaEntrySummary> {
        let Ok(entries) = self.entries.read() else {
            return Vec::new();
        };
        let mut summaries: Vec<_> = entries
            .iter()
            .map(|(key, entry)| QuotaEntrySummary {
                key: key.clone(),
                shape: entry.raw.shape(),
                success: entry.raw.success(),
                last_success_at: entry.last_success_at,
                last_attempt_at: entry.last_attempt_at,
                failure: entry.failure,
            })
            .collect();
        summaries.sort_by_key(|summary| std::cmp::Reverse(summary.last_attempt_at));
        summaries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;
    use crate::services::quota::QuotaAccountService;
    use crate::services::subscription::CredentialStatus;

    fn fake_quota(success: bool) -> SubscriptionQuota {
        SubscriptionQuota {
            tool: "claude".to_string(),
            credential_status: CredentialStatus::Valid,
            credential_message: Some("secret hint".to_string()),
            success,
            tiers: vec![],
            extra_usage: None,
            reset_credits: None,
            credits_balance: None,
            plan_name: None,
            error: (!success).then(|| "boom".to_string()),
            queried_at: Some(0),
        }
    }

    fn fake_result() -> UsageResult {
        UsageResult {
            success: true,
            data: None,
            error: None,
        }
    }

    fn success_of(store: &QuotaStore, key: &QuotaSourceKey) -> Option<bool> {
        store.with_entry(key, |entry| entry.raw().success())
    }

    #[test]
    fn subscription_round_trip() {
        let store = QuotaStore::new();
        let claude = QuotaSourceKey::client_login(AppType::Claude);
        assert!(success_of(&store, &claude).is_none());
        store.put(claude.clone(), fake_quota(true));
        assert_eq!(success_of(&store, &claude), Some(true));
        assert_eq!(
            store.with_entry(&claude, |entry| entry.raw().shape()),
            Some(QuotaShape::Subscription)
        );
        assert!(success_of(&store, &QuotaSourceKey::client_login(AppType::Codex)).is_none());
    }

    #[test]
    fn script_round_trip_and_invalidate() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        assert!(success_of(&store, &key).is_none());
        store.put(key.clone(), fake_result());
        assert_eq!(
            store.with_entry(&key, |entry| entry.raw().as_script().is_some()),
            Some(true)
        );
        store.invalidate(&key);
        assert!(!store.contains(&key));
        // 不在仓库里的键再清一次也没事
        store.invalidate(&key);
    }

    #[test]
    fn provider_keys_isolated_by_app() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::provider(AppType::Claude, "same"),
            fake_result(),
        );
        assert!(store.contains(&QuotaSourceKey::provider(AppType::Claude, "same")));
        assert!(!store.contains(&QuotaSourceKey::provider(AppType::Codex, "same")));
    }

    #[test]
    fn account_keys_isolated_by_service() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::account(QuotaAccountService::Codex, "same"),
            fake_quota(true),
        );
        for other in [
            QuotaAccountService::Claude,
            QuotaAccountService::Xai,
            QuotaAccountService::Agy,
        ] {
            assert!(!store.contains(&QuotaSourceKey::account(other, "same")));
        }
        assert!(store.contains(&QuotaSourceKey::account(QuotaAccountService::Codex, "same")));
    }

    /// 🔴 #7267：同一个 id 的账号键、应用级键、供应商键互不相通。
    #[test]
    fn key_kinds_never_alias_each_other() {
        let store = QuotaStore::new();
        store.put(
            QuotaSourceKey::client_login(AppType::Codex),
            fake_quota(true),
        );
        store.put(
            QuotaSourceKey::provider(AppType::Codex, "id"),
            fake_result(),
        );
        assert!(!store.contains(&QuotaSourceKey::account(QuotaAccountService::Codex, "id")));

        store.invalidate(&QuotaSourceKey::client_login(AppType::Codex));
        assert!(store.contains(&QuotaSourceKey::provider(AppType::Codex, "id")));
    }

    #[test]
    fn failed_result_replaces_raw_but_keeps_last_success_time() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Claude, "a");

        store.put_at(key.clone(), fake_quota(false).into(), 100);
        let times = |store: &QuotaStore| {
            store
                .with_entry(&key, |e| (e.last_success_at(), e.last_attempt_at()))
                .unwrap()
        };
        assert_eq!(times(&store), (None, 100));

        store.put_at(key.clone(), fake_quota(true).into(), 200);
        assert_eq!(times(&store), (Some(200), 200));

        store.put_at(key.clone(), fake_quota(false).into(), 300);
        assert_eq!(times(&store), (Some(200), 300));
        // 失败结果照样覆盖原始数据：读到的是这次的失败，不是上次的成功
        assert_eq!(success_of(&store, &key), Some(false));
        assert_eq!(store.with_entry(&key, |e| e.failure()), Some(None));

        store.put_at(key.clone(), fake_quota(true).into(), 400);
        assert_eq!(times(&store), (Some(400), 400));

        // 清掉再写，成功时间不沿用
        store.invalidate(&key);
        store.put_at(key.clone(), fake_quota(false).into(), 500);
        assert_eq!(times(&store), (None, 500));
    }

    #[test]
    fn put_stamps_the_current_time() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Claude, "p");
        let before = chrono::Utc::now().timestamp_millis();
        store.put(key.clone(), fake_result());
        let (success_at, attempt_at) = store
            .with_entry(&key, |e| (e.last_success_at(), e.last_attempt_at()))
            .unwrap();
        assert!(attempt_at >= before);
        assert_eq!(success_at, Some(attempt_at));
    }

    #[test]
    fn invalidate_all_clears_every_kind_of_key() {
        let store = QuotaStore::new();
        let keys = [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::account(QuotaAccountService::Codex, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Claude, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Xai, "account-1"),
            QuotaSourceKey::account(QuotaAccountService::Agy, "account-1"),
        ];
        for key in &keys {
            store.put(key.clone(), fake_quota(true));
        }
        let script = QuotaSourceKey::provider(AppType::Codex, "provider");
        store.put(script.clone(), fake_result());
        assert_eq!(store.snapshot().len(), keys.len() + 1);

        store.invalidate_all();

        assert!(keys.iter().all(|key| !store.contains(key)));
        assert!(!store.contains(&script));
        assert!(store.snapshot().is_empty());
    }

    #[test]
    fn snapshot_lists_newest_first_without_raw_content() {
        let store = QuotaStore::new();
        let failed = QuotaSourceKey::client_login(AppType::Claude);
        let script = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(failed.clone(), fake_quota(false).into(), 10);
        store.put_at(script.clone(), fake_result().into(), 20);

        let snapshot = store.snapshot();
        assert_eq!(
            snapshot,
            vec![
                QuotaEntrySummary {
                    key: script,
                    shape: QuotaShape::Script,
                    success: true,
                    last_success_at: Some(20),
                    last_attempt_at: 20,
                    failure: None,
                },
                QuotaEntrySummary {
                    key: failed,
                    shape: QuotaShape::Subscription,
                    success: false,
                    last_success_at: None,
                    last_attempt_at: 10,
                    failure: None,
                },
            ]
        );
        let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
        assert!(!json.contains("boom") && !json.contains("secret hint"));
        assert!(json.contains("\"lastAttemptAt\":10") && json.contains("\"kind\":\"provider\""));
    }
}
