//! 失败类别：一次查询为什么没拿到额度。
//!
//! 类别由后端取数处给出（上游状态码、凭据状态、客户端在不在运行），随结果下发给界面；
//! 界面和托盘都只读类别，不匹配报错文案。取数处没有另外标明时，[`classify`] 按凭据状态归类。

use serde::{Deserialize, Serialize};

use super::store::QuotaRaw;
use crate::services::subscription::CredentialStatus;
use crate::services::workbuddy_account::QuotaUnavailable;

/// 瞬时失败后，上一次成功的结果还当可信值显示多久（毫秒）。和界面的 `KEEP_LAST_GOOD_MS`
/// 是同一个窗口：过了就按失败显示。
pub const KEEP_LAST_GOOD_MS: i64 = 10 * 60 * 1000;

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
    /// 配置错误：API Key 无效或为空、未知供应商、脚本或解析出错、上游 4xx
    ConfigError,
    /// 瞬时：网络错误、超时、5xx、429
    Transient,
    /// 这个号现在查不了，显示的是最近一次查到的值
    Unavailable,
}

impl QuotaFailureKind {
    /// 上游回了非 2xx：5xx、429（限流）、408（服务端超时）稍后重试就好，算瞬时；
    /// 其余 4xx（含 401 / 403）是确定性的，立即透出。
    pub fn from_http_status(status: u16) -> Self {
        match status {
            500..=599 | 429 | 408 => Self::Transient,
            _ => Self::ConfigError,
        }
    }

    /// 凭据状态对应的类别；凭据有效时为 `None`（失败原因不在凭据上）。
    pub fn from_credential_status(status: &CredentialStatus) -> Option<Self> {
        match status {
            CredentialStatus::Valid => None,
            CredentialStatus::Expired => Some(Self::LoginExpired),
            CredentialStatus::RefreshPending => Some(Self::TokenRefreshPending),
            CredentialStatus::NotFound | CredentialStatus::ParseError => Some(Self::NoCredentials),
        }
    }

    /// WorkBuddy 这次没能拿到新结果的原因对应的类别。
    pub fn from_workbuddy(unavailable: QuotaUnavailable) -> Self {
        match unavailable {
            QuotaUnavailable::NotRunning | QuotaUnavailable::NotCurrent => Self::Unavailable,
            QuotaUnavailable::NotSignedIn => Self::NoCredentials,
            // 经 WorkBuddy 的本地通道查询失败（401 / 403 已归到没登录）：下次再试
            QuotaUnavailable::Failed => Self::Transient,
        }
    }
}

/// 订阅额度形状的结果（凭据状态 + 成败）没另外标明类别时怎么归。
fn by_credentials(success: bool, status: &CredentialStatus) -> Option<QuotaFailureKind> {
    if success {
        return None;
    }
    // 凭据有效却没查到：上游拒了、回包读不懂之类，重试也一样
    Some(QuotaFailureKind::from_credential_status(status).unwrap_or(QuotaFailureKind::ConfigError))
}

/// 一份结果的失败类别；`None` 表示这是一次成功的查询。取数处标明的类别优先（成功的数据
/// 也可以带类别：这个号现在查不了、给的是上次查到的），没标明的按凭据状态归类。
/// 没有标成功的结果一律不算成功。
pub fn classify(raw: &QuotaRaw) -> Option<QuotaFailureKind> {
    match raw {
        QuotaRaw::Subscription(quota) => quota
            .failure_kind
            .or_else(|| by_credentials(quota.success, &quota.credential_status)),
        QuotaRaw::Script(result) => result
            .failure_kind
            .or((!result.success).then_some(QuotaFailureKind::ConfigError)),
        QuotaRaw::Codebuddy(quota) => quota
            .failure_kind
            .or_else(|| by_credentials(quota.success, &quota.credential_status)),
        QuotaRaw::Workbuddy(quota) => match quota.unavailable {
            Some(unavailable) => Some(QuotaFailureKind::from_workbuddy(unavailable)),
            None if quota.snapshot.is_some() => None,
            None => Some(QuotaFailureKind::Unavailable),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::UsageResult;
    use crate::services::codebuddy_account::CodebuddyQuota;
    use crate::services::subscription::SubscriptionQuota;
    use crate::services::workbuddy_account::WorkBuddyQuota;
    use QuotaFailureKind::*;

    #[test]
    fn http_status_is_transient_only_for_5xx_429_and_408() {
        let cases = [
            (500, Transient),
            (502, Transient),
            (503, Transient),
            (504, Transient),
            (599, Transient),
            (429, Transient),
            (408, Transient),
            (400, ConfigError),
            (401, ConfigError),
            (403, ConfigError),
            (404, ConfigError),
            (422, ConfigError),
            (302, ConfigError),
        ];
        for (status, expected) in cases {
            assert_eq!(
                QuotaFailureKind::from_http_status(status),
                expected,
                "HTTP {status}"
            );
        }
    }

    #[test]
    fn every_credential_status_maps_to_its_own_kind() {
        let cases = [
            (CredentialStatus::Valid, None),
            (CredentialStatus::Expired, Some(LoginExpired)),
            (CredentialStatus::RefreshPending, Some(TokenRefreshPending)),
            (CredentialStatus::NotFound, Some(NoCredentials)),
            (CredentialStatus::ParseError, Some(NoCredentials)),
        ];
        for (status, expected) in cases {
            assert_eq!(
                QuotaFailureKind::from_credential_status(&status),
                expected,
                "{status:?}"
            );
        }
    }

    fn subscription(
        success: bool,
        status: CredentialStatus,
        kind: Option<QuotaFailureKind>,
    ) -> QuotaRaw {
        let mut quota = SubscriptionQuota::error("claude", status, "boom".to_string());
        quota.success = success;
        quota.failure_kind = kind;
        QuotaRaw::Subscription(quota)
    }

    fn script(success: bool, kind: Option<QuotaFailureKind>) -> QuotaRaw {
        QuotaRaw::Script(UsageResult {
            failure_kind: kind,
            success,
            data: None,
            error: None,
        })
    }

    fn workbuddy(snapshot: bool, unavailable: Option<QuotaUnavailable>) -> QuotaRaw {
        let snapshot = snapshot.then(|| {
            serde_json::from_value(serde_json::json!({
                "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
            }))
            .expect("snapshot fixture")
        });
        QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot,
            current: true,
            unavailable,
            error: None,
        })
    }

    #[test]
    fn results_are_classified_by_what_the_fetcher_reported() {
        let cases: Vec<(&str, QuotaRaw, Option<QuotaFailureKind>)> = vec![
            (
                "成功",
                subscription(true, CredentialStatus::Valid, None),
                None,
            ),
            (
                "上游 5xx（取数处标明）",
                subscription(false, CredentialStatus::Valid, Some(Transient)),
                Some(Transient),
            ),
            (
                "上游 401：登录过期，不是瞬时",
                subscription(false, CredentialStatus::Expired, None),
                Some(LoginExpired),
            ),
            (
                "令牌待刷新",
                subscription(false, CredentialStatus::RefreshPending, None),
                Some(TokenRefreshPending),
            ),
            (
                "没登录",
                QuotaRaw::Subscription(SubscriptionQuota::not_found("codex")),
                Some(NoCredentials),
            ),
            (
                "凭据读不懂",
                subscription(false, CredentialStatus::ParseError, None),
                Some(NoCredentials),
            ),
            (
                "凭据有效但没查到、没标类别：确定性失败",
                subscription(false, CredentialStatus::Valid, None),
                Some(ConfigError),
            ),
            (
                "给的是上次查到的（数据本身是成功的）",
                subscription(true, CredentialStatus::Valid, Some(Unavailable)),
                Some(Unavailable),
            ),
            ("脚本成功", script(true, None), None),
            ("脚本失败没标类别", script(false, None), Some(ConfigError)),
            (
                "脚本上游 429",
                script(false, Some(Transient)),
                Some(Transient),
            ),
            ("空结果不算成功", script(false, None), Some(ConfigError)),
            (
                "CodeBuddy 登录过期",
                QuotaRaw::Codebuddy(CodebuddyQuota::failed(CredentialStatus::Expired, "x")),
                Some(LoginExpired),
            ),
            (
                "CodeBuddy 连不上",
                QuotaRaw::Codebuddy(
                    CodebuddyQuota::failed(CredentialStatus::Valid, "x").transient(),
                ),
                Some(Transient),
            ),
            ("WorkBuddy 新结果", workbuddy(true, None), None),
            (
                "WorkBuddy 没在运行",
                workbuddy(true, Some(QuotaUnavailable::NotRunning)),
                Some(Unavailable),
            ),
            (
                "WorkBuddy 不是当前号",
                workbuddy(false, Some(QuotaUnavailable::NotCurrent)),
                Some(Unavailable),
            ),
            (
                "WorkBuddy 没登录",
                workbuddy(true, Some(QuotaUnavailable::NotSignedIn)),
                Some(NoCredentials),
            ),
            (
                "WorkBuddy 查询失败",
                workbuddy(true, Some(QuotaUnavailable::Failed)),
                Some(Transient),
            ),
            (
                "WorkBuddy 空结果不算成功",
                workbuddy(false, None),
                Some(Unavailable),
            ),
        ];
        for (name, raw, expected) in cases {
            assert_eq!(classify(&raw), expected, "{name}");
        }
    }
}
