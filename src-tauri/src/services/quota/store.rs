//! 额度快照仓库本体：来源键 → 最近一次查询结果。

use std::collections::HashMap;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use super::copilot::CopilotQuota;
use super::failure::{classify, QuotaFailureKind, QuotaFetchError, KEEP_LAST_GOOD_MS};
use super::key::QuotaSourceKey;
use crate::provider::UsageResult;
use crate::services::codebuddy_account::CodebuddyQuota;
use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};

/// 原始查询结果，现有类型原样保存。条目只活在仓库的 map 里，不为省这点体积再多一次堆分配。
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum QuotaRaw {
    Subscription(SubscriptionQuota),
    Script(UsageResult),
    /// GitHub Copilot 账号的原始用量（三项额度各带次数）
    Copilot(CopilotQuota),
    /// CodeBuddy 账号的套餐与积分
    Codebuddy(CodebuddyQuota),
    /// WorkBuddy 账号的套餐与积分（带这次没刷新成的原因）
    Workbuddy(WorkBuddyQuota),
}

/// 原始结果是哪种形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaShape {
    Subscription,
    Script,
    Copilot,
    Codebuddy,
    Workbuddy,
}

impl QuotaRaw {
    /// 原始结果自己标的成败（脚本结果、订阅额度的 `success`）；带了失败类别的成功数据
    /// （给的是上次查到的）也算，类别看 [`classify`]。
    pub fn success(&self) -> bool {
        match self {
            Self::Subscription(quota) => quota.success,
            Self::Script(result) => result.success,
            Self::Copilot(quota) => quota.usage.is_some(),
            Self::Codebuddy(quota) => quota.success,
            Self::Workbuddy(quota) => quota.snapshot.is_some(),
        }
    }

    pub fn shape(&self) -> QuotaShape {
        match self {
            Self::Subscription(_) => QuotaShape::Subscription,
            Self::Script(_) => QuotaShape::Script,
            Self::Copilot(_) => QuotaShape::Copilot,
            Self::Codebuddy(_) => QuotaShape::Codebuddy,
            Self::Workbuddy(_) => QuotaShape::Workbuddy,
        }
    }

    pub fn as_subscription(&self) -> Option<&SubscriptionQuota> {
        match self {
            Self::Subscription(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn as_script(&self) -> Option<&UsageResult> {
        match self {
            Self::Script(result) => Some(result),
            _ => None,
        }
    }

    /// 把归好的失败类别写回结果里，随结果下发给界面（WorkBuddy 的结果自己带着原因）。
    pub fn stamped(mut self) -> Self {
        let kind = classify(&self);
        match &mut self {
            Self::Subscription(quota) => quota.failure_kind = kind,
            Self::Script(result) => result.failure_kind = kind,
            Self::Copilot(quota) => quota.failure_kind = kind,
            Self::Codebuddy(quota) => quota.failure_kind = kind,
            Self::Workbuddy(_) => {}
        }
        self
    }

    pub fn into_subscription(self) -> Option<SubscriptionQuota> {
        match self {
            Self::Subscription(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn into_script(self) -> Option<UsageResult> {
        match self {
            Self::Script(result) => Some(result),
            _ => None,
        }
    }

    /// 原始结果的 JSON（和各命令返回给界面的形状一样），随事件下发。
    pub fn to_json(&self) -> serde_json::Value {
        let json = match self {
            Self::Subscription(quota) => serde_json::to_value(quota),
            Self::Script(result) => serde_json::to_value(result),
            Self::Copilot(quota) => serde_json::to_value(quota),
            Self::Codebuddy(quota) => serde_json::to_value(quota),
            Self::Workbuddy(quota) => serde_json::to_value(quota),
        };
        json.unwrap_or(serde_json::Value::Null)
    }

    pub fn as_copilot(&self) -> Option<&CopilotQuota> {
        match self {
            Self::Copilot(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn into_copilot(self) -> Option<CopilotQuota> {
        match self {
            Self::Copilot(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn into_codebuddy(self) -> Option<CodebuddyQuota> {
        match self {
            Self::Codebuddy(quota) => Some(quota),
            _ => None,
        }
    }

    pub fn into_workbuddy(self) -> Option<WorkBuddyQuota> {
        match self {
            Self::Workbuddy(quota) => Some(quota),
            _ => None,
        }
    }

    /// 没取数、仓库里也没有快照时给命令返回的空结果：什么额度都没有，界面不显示。
    pub(super) fn absent(shape: QuotaShape) -> Self {
        match shape {
            QuotaShape::Subscription => Self::Subscription(SubscriptionQuota::not_found("")),
            QuotaShape::Script => Self::Script(UsageResult {
                failure_kind: Some(QuotaFailureKind::Unavailable),
                success: false,
                data: None,
                error: None,
            }),
            QuotaShape::Copilot => {
                Self::Copilot(CopilotQuota::failed(QuotaFailureKind::Unavailable, None))
            }
            QuotaShape::Codebuddy => {
                let mut quota = CodebuddyQuota::failed(CredentialStatus::NotFound, "");
                quota.error = None;
                Self::Codebuddy(quota)
            }
            QuotaShape::Workbuddy => Self::Workbuddy(WorkBuddyQuota {
                snapshot: None,
                current: false,
                unavailable: None,
                error: None,
            }),
        }
    }

    /// 取数以报错告终、没有结果时的占位：仓库里记下“查过、因为什么没查到”，托盘和诊断命令
    /// 才看得到。凭据状态跟着类别走，托盘按它决定不显示、提示登录过期还是按失败显示。
    pub(super) fn failure(shape: QuotaShape, kind: QuotaFailureKind, message: &str) -> Self {
        let status = match kind {
            QuotaFailureKind::NoCredentials => CredentialStatus::NotFound,
            QuotaFailureKind::LoginExpired => CredentialStatus::Expired,
            QuotaFailureKind::TokenRefreshPending => CredentialStatus::RefreshPending,
            QuotaFailureKind::ConfigError
            | QuotaFailureKind::Transient
            | QuotaFailureKind::Unavailable => CredentialStatus::Valid,
        };
        match shape {
            QuotaShape::Subscription => {
                let mut quota = SubscriptionQuota::error("", status, message.to_string());
                quota.failure_kind = Some(kind);
                Self::Subscription(quota)
            }
            QuotaShape::Script => Self::Script(UsageResult {
                failure_kind: Some(kind),
                success: false,
                data: None,
                error: Some(message.to_string()),
            }),
            QuotaShape::Copilot => {
                Self::Copilot(CopilotQuota::failed(kind, Some(message.to_string())))
            }
            QuotaShape::Codebuddy => {
                let mut quota = CodebuddyQuota::failed(status, message);
                quota.failure_kind = Some(kind);
                Self::Codebuddy(quota)
            }
            // WorkBuddy 的结果只分「没登录」和「没查成」，类别另记在条目上
            QuotaShape::Workbuddy => Self::Workbuddy(WorkBuddyQuota {
                snapshot: None,
                current: false,
                unavailable: Some(match kind {
                    QuotaFailureKind::NoCredentials => QuotaUnavailable::NotSignedIn,
                    _ => QuotaUnavailable::Failed,
                }),
                error: Some(message.to_string()),
            }),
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

impl From<CopilotQuota> for QuotaRaw {
    fn from(quota: CopilotQuota) -> Self {
        Self::Copilot(quota)
    }
}

impl From<CodebuddyQuota> for QuotaRaw {
    fn from(quota: CodebuddyQuota) -> Self {
        Self::Codebuddy(quota)
    }
}

impl From<WorkBuddyQuota> for QuotaRaw {
    fn from(quota: WorkBuddyQuota) -> Self {
        Self::Workbuddy(quota)
    }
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

    /// 最近一次查询的失败类别；`None` 表示最近一次是成功的。
    pub fn failure(&self) -> Option<QuotaFailureKind> {
        self.failure
    }

    /// 现在该拿来展示的原始结果。瞬时失败时仓库里留着上一次成功的结果：成功后
    /// [`KEEP_LAST_GOOD_MS`] 内照常展示它；过了、或者根本没有成功过，返回 `None`，按失败
    /// 显示。其余情况就是最近一次的结果（确定性失败的结果里带着原因）。
    pub fn shown_at(&self, now: i64) -> Option<&QuotaRaw> {
        if self.failure != Some(QuotaFailureKind::Transient) {
            return Some(&self.raw);
        }
        let trusted = classify(&self.raw).is_none()
            && self
                .last_success_at
                .is_some_and(|at| now.saturating_sub(at) < KEEP_LAST_GOOD_MS);
        trusted.then_some(&self.raw)
    }

    /// 同 [`Self::shown_at`]，按现在的时间。
    pub fn shown(&self) -> Option<&QuotaRaw> {
        self.shown_at(now_millis())
    }
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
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
    /// 这个条目现在还拿不拿来展示（见 [`QuotaEntry::shown`]）：瞬时失败后上一次成功的结果
    /// 过了展示窗口、或从没成功过时为否，界面和托盘按失败显示
    pub shown: bool,
}

/// 瞬时失败的结果来了，条目里原有的原始结果留不留：上一次成功的数据留着继续显示；
/// 已有的确定性失败也留着（见 [`transient_over`]）。
fn keeps_through_transient(entry: &QuotaEntry) -> bool {
    classify(&entry.raw).is_none()
        || entry
            .failure
            .is_some_and(QuotaFailureKind::is_deterministic)
}

/// 瞬时失败落在已有条目上之后的失败类别：已有的确定性失败不降级（「登录过期」不会因为
/// 后来一次断网变成笼统的失败），其余记成瞬时。
fn transient_over(entry: &QuotaEntry) -> Option<QuotaFailureKind> {
    entry
        .failure
        .filter(|kind| kind.is_deterministic())
        .or(Some(QuotaFailureKind::Transient))
}

#[derive(Default)]
pub struct QuotaStore {
    entries: RwLock<HashMap<QuotaSourceKey, QuotaEntry>>,
}

impl QuotaStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入一次查询结果，返回写入后的快照。
    /// - 成功：覆盖原始数据，推进两个时间戳。
    /// - 瞬时失败：上一次成功的数据留着（见 [`QuotaEntry::shown_at`]），只记失败类别和
    ///   这次尝试的时间；没有成功数据可留时才存这次的失败结果。
    /// - 其余失败：覆盖原始数据（旧额度已不可信，托盘据此收掉数字、给出原因）。
    ///
    /// 只有统一刷新入口（`super::refresh`）写仓库，别处拿不到这个方法。
    pub(super) fn put(&self, key: QuotaSourceKey, raw: impl Into<QuotaRaw>) -> Option<QuotaEntry> {
        self.put_at(key, raw.into(), now_millis())
    }

    /// 取数以报错告终（没有结果）：按报错带的类别记一次失败。
    /// - 瞬时（传输层失败）：只记这次尝试，已有的数据不动；
    /// - 其余：和确定性失败的结果一样，覆盖原始数据。
    pub(super) fn put_error(
        &self,
        key: QuotaSourceKey,
        error: &QuotaFetchError,
    ) -> Option<QuotaEntry> {
        self.put_error_at(key, error, now_millis())
    }

    /// 把落盘的上一次结果装回仓库：只在这个键还没有快照时装，已有的（哪怕是失败占位）不动；
    /// 返回装没装。装回来的不算这个进程里的一次成功查询（`last_success_at` 为空），带着
    /// 「现在查不了」的类别，所以从不算新，下一次刷新照常去查。
    ///
    /// 和 [`Self::put`] 一样只有统一刷新入口（`super::refresh::last_known`）调。
    pub(super) fn restore(&self, key: QuotaSourceKey, raw: QuotaRaw) -> bool {
        let raw = raw.stamped();
        let failure = classify(&raw);
        let Ok(mut entries) = self.entries.write() else {
            return false;
        };
        if entries.contains_key(&key) {
            return false;
        }
        entries.insert(
            key,
            QuotaEntry {
                raw,
                last_success_at: None,
                last_attempt_at: now_millis(),
                failure,
            },
        );
        true
    }

    /// 测试里往仓库放一份结果（等同刷新入口取到它）。
    #[cfg(test)]
    pub fn seed(&self, key: QuotaSourceKey, raw: impl Into<QuotaRaw>) {
        self.put(key, raw);
    }

    /// 测试里记一次取数报错（传输层失败）。
    #[cfg(test)]
    pub fn seed_error(&self, key: QuotaSourceKey, message: &str) {
        self.put_error(key, &QuotaFetchError::transient(message));
    }

    /// 测试里记一次带类别的取数报错。
    #[cfg(test)]
    pub fn seed_fetch_error(&self, key: QuotaSourceKey, error: &QuotaFetchError) {
        self.put_error(key, error);
    }

    pub(super) fn put_at(
        &self,
        key: QuotaSourceKey,
        raw: QuotaRaw,
        now: i64,
    ) -> Option<QuotaEntry> {
        let raw = raw.stamped();
        let failure = classify(&raw);
        let mut entries = self.entries.write().ok()?;
        let previous = entries.get(&key);
        let last_success_at = match failure {
            None => Some(now),
            Some(_) => previous.and_then(|entry| entry.last_success_at),
        };
        let transient = failure == Some(QuotaFailureKind::Transient);
        let entry = match previous {
            Some(entry) if transient && keeps_through_transient(entry) => QuotaEntry {
                raw: entry.raw.clone(),
                last_success_at,
                last_attempt_at: now,
                failure: transient_over(entry),
            },
            _ => QuotaEntry {
                raw,
                last_success_at,
                last_attempt_at: now,
                failure,
            },
        };
        entries.insert(key, entry.clone());
        Some(entry)
    }

    pub(super) fn put_error_at(
        &self,
        key: QuotaSourceKey,
        error: &QuotaFetchError,
        now: i64,
    ) -> Option<QuotaEntry> {
        let mut entries = self.entries.write().ok()?;
        let previous = entries.get(&key);
        let last_success_at = previous.and_then(|entry| entry.last_success_at);
        let transient = error.kind == QuotaFailureKind::Transient;
        let entry = match previous {
            // 传输报错不知道这个键现在怎样：数据留着，只记这次尝试
            Some(entry) if transient => QuotaEntry {
                raw: entry.raw.clone(),
                last_success_at,
                last_attempt_at: now,
                failure: transient_over(entry),
            },
            _ => QuotaEntry {
                raw: QuotaRaw::failure(key.shape(), error.kind, &error.message),
                last_success_at,
                last_attempt_at: now,
                failure: Some(error.kind),
            },
        };
        entries.insert(key, entry.clone());
        Some(entry)
    }

    /// 这个键现在的快照（整条拷贝）。
    pub fn get(&self, key: &QuotaSourceKey) -> Option<QuotaEntry> {
        self.with_entry(key, QuotaEntry::clone)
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

    /// 清掉键满足条件的快照（账号登出、卡片关掉查询之后，见 `super::forget`）。
    pub(super) fn remove_where(&self, gone: impl Fn(&QuotaSourceKey) -> bool) {
        if let Ok(mut entries) = self.entries.write() {
            entries.retain(|key, _| !gone(key));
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
        self.snapshot_at(now_millis())
    }

    fn snapshot_at(&self, now: i64) -> Vec<QuotaEntrySummary> {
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
                shown: entry.shown_at(now).is_some(),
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
            failure_kind: None,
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
            failure_kind: None,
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

    fn copilot(remaining: i64) -> CopilotQuota {
        CopilotQuota::fetched(crate::services::quota::copilot::tests::usage(
            300, remaining,
        ))
    }

    fn copilot_remaining(store: &QuotaStore, key: &QuotaSourceKey) -> Option<i64> {
        store
            .with_entry(key, |entry| {
                let usage = entry.shown()?.as_copilot()?.usage.as_ref()?;
                Some(usage.quota_snapshots.premium_interactions.remaining)
            })
            .flatten()
    }

    /// Copilot 账号键下只有一种形状：GitHub 的原始用量。写进去读得回来，成败和失败类别
    /// 都按它自己的规则归。
    #[test]
    fn copilot_account_keys_hold_the_raw_usage() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Copilot, "gh");
        assert_eq!(key.shape(), QuotaShape::Copilot);

        store.put_at(key.clone(), copilot(180).into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.raw().shape(), QuotaShape::Copilot);
        assert!(entry.raw().success());
        assert_eq!(entry.failure(), None);
        assert_eq!(entry.last_success_at(), Some(1_000));
        assert_eq!(copilot_remaining(&store, &key), Some(180));
        assert_eq!(
            entry.raw().to_json()["usage"]["quota_snapshots"]["premium_interactions"]["remaining"],
            serde_json::json!(180)
        );

        // 瞬时失败：上一次查到的用量留着，窗口内照常展示
        store.put_error_at(key.clone(), &transport("timed out"), 2_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert!(entry.shown_at(1_000 + KEEP_LAST_GOOD_MS - 1).is_some());
        assert!(entry.shown_at(1_000 + KEEP_LAST_GOOD_MS).is_none());
        assert_eq!(
            copilot_remaining(&store, &key),
            None,
            "真实时间早过了展示窗口"
        );

        // 确定性失败：换成带类别的失败占位，旧用量不再留
        store.put_error_at(
            key.clone(),
            &QuotaFetchError::login_expired("token rejected"),
            3_000,
        );
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.raw().shape(), QuotaShape::Copilot);
        assert!(!entry.raw().success());
        assert_eq!(entry.failure(), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(
            entry.raw().as_copilot().and_then(|q| q.error.as_deref()),
            Some("token rejected")
        );

        // 诊断快照里看得到这一条
        let summary = &store.snapshot_at(3_000)[0];
        assert_eq!(
            (summary.key.clone(), summary.shape, summary.success),
            (key, QuotaShape::Copilot, false)
        );
        assert_eq!(summary.failure, Some(QuotaFailureKind::LoginExpired));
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
        // 确定性失败照样覆盖原始数据：读到的是这次的失败，不是上次的成功
        assert_eq!(success_of(&store, &key), Some(false));
        assert_eq!(
            store.with_entry(&key, |e| e.failure()),
            Some(Some(QuotaFailureKind::ConfigError))
        );

        store.put_at(key.clone(), fake_quota(true).into(), 400);
        assert_eq!(times(&store), (Some(400), 400));

        // 清掉再写，成功时间不沿用
        store.invalidate(&key);
        store.put_at(key.clone(), fake_quota(false).into(), 500);
        assert_eq!(times(&store), (None, 500));
    }

    fn transient_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            failure_kind: Some(QuotaFailureKind::Transient),
            ..fake_quota(false)
        }
    }

    /// 瞬时失败不覆盖上一次成功的数据：窗口内照常展示，过了按失败显示。
    #[test]
    fn transient_failure_keeps_the_last_good_result_for_ten_minutes() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(key.clone(), fake_quota(true).into(), 1_000);
        store.put_at(key.clone(), transient_quota().into(), 2_000);

        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        assert!(entry.raw().success(), "上一次成功的数据还在");
        let shown = |now| entry.shown_at(now).map(QuotaRaw::success);
        assert_eq!(shown(1_000 + KEEP_LAST_GOOD_MS - 1), Some(true));
        assert_eq!(shown(1_000 + KEEP_LAST_GOOD_MS), None, "到 10 分钟就过期");

        // 之后的确定性失败立即透出，旧数据不再留
        store.put_at(key.clone(), fake_quota(false).into(), 3_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert_eq!(entry.shown_at(3_000).map(QuotaRaw::success), Some(false));
        // 再来一次瞬时失败也不会把已经失效的旧额度带回来，原因也还是那次确定性失败
        store.put_at(key.clone(), transient_quota().into(), 4_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert_eq!(entry.last_attempt_at(), 4_000);
        assert_eq!(entry.shown_at(4_000).map(QuotaRaw::success), Some(false));
    }

    /// 从没成功过的瞬时失败：没有可展示的值，按失败显示。
    #[test]
    fn transient_failure_without_a_good_result_shows_as_failed() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::client_login(AppType::Claude);
        store.put_at(key.clone(), transient_quota().into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.last_success_at(), None);
        assert!(entry.shown_at(1_001).is_none());
    }

    /// 取数报错（没有结果）：记一次瞬时失败的尝试，已有的成功数据和它的时间不动。
    #[test]
    fn transport_error_records_the_attempt_and_keeps_existing_data() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(key.clone(), fake_result().into(), 1_000);
        store.put_error_at(key.clone(), &transport("Network error: timed out"), 2_000);

        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(
            (entry.last_success_at(), entry.last_attempt_at()),
            (Some(1_000), 2_000)
        );
        assert!(entry.raw().success());
        assert!(entry.shown_at(2_000).is_some());

        // 再成功一次，失败类别清掉
        store.put_at(key.clone(), fake_result().into(), 3_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), None);
        assert_eq!(entry.last_success_at(), Some(3_000));
    }

    /// 还没有任何快照就报错：存一份对应形状的失败占位，诊断命令和托盘看得到这次尝试。
    #[test]
    fn transport_error_on_an_empty_key_stores_a_failed_placeholder_of_its_shape() {
        let store = QuotaStore::new();
        let keys = [
            (
                QuotaSourceKey::client_login(AppType::Claude),
                QuotaShape::Subscription,
            ),
            (
                QuotaSourceKey::provider(AppType::Codex, "pid"),
                QuotaShape::Script,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Copilot, "gh"),
                QuotaShape::Copilot,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb"),
                QuotaShape::Codebuddy,
            ),
            (
                QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb"),
                QuotaShape::Workbuddy,
            ),
        ];
        for (key, shape) in keys {
            store.put_error_at(key.clone(), &transport("boom"), 5);
            let entry = store.get(&key).unwrap();
            assert_eq!(entry.raw().shape(), shape, "{key:?}");
            assert!(!entry.raw().success());
            assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
            assert_eq!(entry.last_success_at(), None);
            assert!(entry.shown_at(6).is_none());
        }
    }

    fn transport(message: &str) -> QuotaFetchError {
        QuotaFetchError::transient(message)
    }

    fn expired_quota() -> SubscriptionQuota {
        SubscriptionQuota {
            credential_status: CredentialStatus::Expired,
            ..fake_quota(false)
        }
    }

    /// 确定性的报错（没有账号、上游拒了凭据、配置不对）按它的类别记，覆盖旧数据；
    /// 每种形状的占位都读得出这个类别。
    #[test]
    fn classified_errors_are_stored_under_their_own_kind() {
        use QuotaFailureKind::*;
        let keys = [
            QuotaSourceKey::client_login(AppType::Claude),
            QuotaSourceKey::provider(AppType::Codex, "pid"),
            QuotaSourceKey::account(QuotaAccountService::Copilot, "gh"),
            QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb"),
        ];
        for key in keys {
            for kind in [NoCredentials, LoginExpired, ConfigError] {
                let store = QuotaStore::new();
                match key.shape() {
                    QuotaShape::Script => store.put_at(key.clone(), fake_result().into(), 1_000),
                    QuotaShape::Subscription => {
                        store.put_at(key.clone(), fake_quota(true).into(), 1_000)
                    }
                    QuotaShape::Copilot => store.put_at(key.clone(), copilot(180).into(), 1_000),
                    _ => None,
                };
                store.put_error_at(key.clone(), &QuotaFetchError::new(kind, "boom"), 2_000);
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(kind), "{key:?}");
                assert_eq!(classify(entry.raw()), Some(kind), "{key:?}");
                assert!(!entry.raw().success(), "{key:?} {kind:?}：旧数据不再留");
                assert_eq!(entry.last_attempt_at(), 2_000);
                assert_eq!(
                    entry.shown_at(2_000).map(QuotaRaw::success),
                    Some(false),
                    "{key:?} {kind:?}：确定性失败立即透出"
                );
            }
        }

        // WorkBuddy 的结果自己只分「没登录」和「没查成」，类别记在条目上
        let key = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb");
        let store = QuotaStore::new();
        store.put_error_at(key.clone(), &QuotaFetchError::no_credentials("gone"), 1);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(NoCredentials));
        assert_eq!(classify(entry.raw()), Some(NoCredentials));
    }

    /// 已经是确定性失败的条目，后来的瞬时失败（报错或结果）不把它降级：原因、原始结果都
    /// 留着，只推进尝试时间。
    #[test]
    fn transient_failures_do_not_downgrade_a_deterministic_failure() {
        use QuotaFailureKind::*;
        let key = QuotaSourceKey::account(QuotaAccountService::Codex, "a");
        let cases: [(&str, SubscriptionQuota, QuotaFailureKind); 3] = [
            ("登录过期", expired_quota(), LoginExpired),
            (
                "没登录",
                SubscriptionQuota::not_found("codex"),
                NoCredentials,
            ),
            ("配置错误", fake_quota(false), ConfigError),
        ];
        for (name, raw, kind) in cases {
            for by_error in [true, false] {
                let store = QuotaStore::new();
                store.put_at(key.clone(), raw.clone().into(), 1_000);
                if by_error {
                    store.put_error_at(key.clone(), &transport("timed out"), 2_000);
                } else {
                    store.put_at(key.clone(), transient_quota().into(), 2_000);
                }
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(kind), "{name}");
                assert_eq!(classify(entry.raw()), Some(kind), "{name}");
                assert_eq!(entry.last_attempt_at(), 2_000, "{name}");
                assert!(entry.shown_at(2_000).is_some(), "{name}：照旧按原因显示");
            }
        }

        // 确定性的报错落在已有的确定性失败上：换成新的原因
        let store = QuotaStore::new();
        store.put_at(key.clone(), expired_quota().into(), 1_000);
        store.put_error_at(key.clone(), &QuotaFetchError::no_credentials("gone"), 2_000);
        assert_eq!(store.get(&key).unwrap().failure(), Some(NoCredentials));
    }

    /// 带着「查不了」类别的成功数据（给的是上次查到的）：照常展示，但不算一次新的成功。
    #[test]
    fn unavailable_result_is_shown_without_counting_as_a_success() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "a");
        store.put_at(key.clone(), fake_quota(true).unavailable().into(), 1_000);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        assert_eq!(entry.last_success_at(), None);
        assert_eq!(
            entry
                .shown_at(1_000 + KEEP_LAST_GOOD_MS * 3)
                .map(QuotaRaw::success),
            Some(true)
        );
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
                    shown: true,
                },
                QuotaEntrySummary {
                    key: failed,
                    shape: QuotaShape::Subscription,
                    success: false,
                    last_success_at: None,
                    last_attempt_at: 10,
                    failure: Some(QuotaFailureKind::ConfigError),
                    shown: true,
                },
            ]
        );
        let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
        assert!(!json.contains("boom") && !json.contains("secret hint"));
        assert!(json.contains("\"lastAttemptAt\":10") && json.contains("\"kind\":\"provider\""));
    }

    /// 摘要里的「还在不在展示」：瞬时失败后，上一次成功的结果过了展示窗口就不再展示。
    #[test]
    fn snapshot_says_whether_each_entry_is_still_shown() {
        let store = QuotaStore::new();
        let key = QuotaSourceKey::provider(AppType::Codex, "pid");
        store.put_at(key.clone(), fake_result().into(), 0);
        store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), 1_000);

        let shown = |now| store.snapshot_at(now)[0].shown;
        assert!(shown(KEEP_LAST_GOOD_MS - 1));
        assert!(!shown(KEEP_LAST_GOOD_MS));
        let summary = &store.snapshot_at(KEEP_LAST_GOOD_MS)[0];
        assert!(summary.success, "仓库里留着的还是那份成功数据");
        assert_eq!(summary.failure, Some(QuotaFailureKind::Transient));
    }
}
