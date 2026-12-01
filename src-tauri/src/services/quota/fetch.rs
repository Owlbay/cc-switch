//! 按服务取数：每种来源键、每家账号服务怎么查，以及取数前后跟具体服务有关的那些事
//! （慢查询排队、Antigravity 客户端登录键归谁、WorkBuddy 的「是不是当前登录」）。
//!
//! 什么时候查、结果怎么落仓库不在这里：那是刷新入口（`super::refresh`）的事，本文件不写仓库。

use tauri::Manager;

use super::copilot::CopilotQuota;
use super::failure::{classify, QuotaFailureKind, QuotaFetchError};
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::refresh::{is_agy, last_known, QuotaRequest};
use super::store::{QuotaRaw, QuotaStore};
use crate::app_config::AppType;
use crate::proxy::providers::copilot_auth::CopilotAuthError;
use crate::services::claude_account::AccountPlan;

/// 取数处给出的一次结果。
pub(crate) struct Fetched {
    pub raw: QuotaRaw,
    /// 同一份结果还属于这些键（agy 当前登录的号：客户端登录的键和它的账号键是同一份）
    pub also: Vec<QuotaSourceKey>,
    /// Claude 账号凭据里记的套餐，随结果带回给命令
    pub claude_plan: Option<AccountPlan>,
    /// Antigravity：这份结果是替 agy 登着的哪个号实时查的（不知道是哪个号时为 `None`）
    pub agy_live_account: Option<String>,
}

impl<T: Into<QuotaRaw>> From<T> for Fetched {
    fn from(raw: T) -> Self {
        Self {
            raw: raw.into(),
            also: Vec::new(),
            claude_plan: None,
            agy_live_account: None,
        }
    }
}

/// Antigravity 起 agy 进程的查询一次只跑一个（一次七八秒）。
static AGY_LIVE_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// WorkBuddy 的本地通道一次只开一条会话。
static WORKBUDDY_GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 客户端登录的键下那份 Antigravity 额度是替哪个号查的（不知道是哪个号时为 `None`）。
/// agy 的登录会在别处被换掉（切号、终端里 `/login`），键还是那个键，额度已经是别人的了。
static AGY_CLIENT_LOGIN_OWNER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// agy 现在登着哪个号。一次刷新只读一次钥匙串（[`AgyLogin::read`]），清上一个号的额度、
/// 排队、取数都用这一次读到的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AgyLogin {
    /// 这次查的不是 Antigravity，或者没有账号管理器：没读
    NotRead,
    /// 钥匙串读不出来：不知道登着谁
    Unreadable,
    /// 读到了：登着的号（没登录、登着的号没收录时为 `None`；不能切号的平台恒为 `None`）
    Current(Option<String>),
}

impl AgyLogin {
    /// 查 Antigravity 的键读一次 agy 现在的登录，别的键不读。
    pub(super) async fn read(app: &tauri::AppHandle, key: &QuotaSourceKey) -> Self {
        if !is_agy(key) {
            return Self::NotRead;
        }
        let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
            return Self::NotRead;
        };
        match accounts.0.try_current_account_id().await {
            Ok(current) => Self::Current(current),
            Err(error) => {
                log::warn!("[AgyAccount] 读取 agy 当前登录失败: {error}");
                Self::Unreadable
            }
        }
    }

    /// 登着的号；没读、读不出来时为 `None`。
    fn account(&self) -> Option<&str> {
        match self {
            Self::Current(current) => current.as_deref(),
            Self::NotRead | Self::Unreadable => None,
        }
    }
}

/// 客户端登录的键被清掉了（切号、换卡）：归属跟着清，下一次写那个键时重新记。
pub(super) fn forget_agy_client_login_owner() {
    if let Ok(mut owner) = AGY_CLIENT_LOGIN_OWNER.lock() {
        *owner = None;
    }
}

/// 这次刷新写了客户端登录的键：记下那份额度是替哪个号查的。没写到那个键（按账号查、
/// 没查到）时不动——那个键下还是上一份结果，归属也还是上一个号。
pub(super) fn note_agy_client_login_owner(
    written: &[QuotaSourceKey],
    live_account: &Option<String>,
) {
    let client_login = QuotaSourceKey::client_login(AppType::Agy);
    if !written.contains(&client_login) {
        return;
    }
    if let Ok(mut owner) = AGY_CLIENT_LOGIN_OWNER.lock() {
        owner.clone_from(live_account);
    }
}

/// agy 换了登录之后，客户端登录的键下那份额度是上一个号的：清掉，不拿来复用也不再显示。
///
/// 只清确实是额度数据的条目。失败占位不清：它不是谁的额度，清了反而丢掉「刚查过、没查到」
/// 的记录，agy 一直超时的时候每次悬停都会再起一次 agy。登录读不出来时也不清：不知道换没换。
pub(super) fn drop_agy_quota_of_previous_login(
    store: &QuotaStore,
    key: &QuotaSourceKey,
    login: &AgyLogin,
) {
    // 不能切号的平台不知道登着谁，也就谈不上换了号
    if crate::services::agy_account::keychain::supported() {
        drop_quota_of_previous_login(store, key, login);
    }
}

fn drop_quota_of_previous_login(store: &QuotaStore, key: &QuotaSourceKey, login: &AgyLogin) {
    let client_login = matches!(key, QuotaSourceKey::ClientLogin { app } if *app == AppType::Agy);
    let AgyLogin::Current(current) = login else {
        return;
    };
    if !client_login {
        return;
    }
    // 「查不了、给的是上次查到的」那种带着失败类别，本来就不复用，每次都会重读
    let holds_quota = store
        .with_entry(key, |entry| classify(entry.raw()).is_none())
        .unwrap_or(false);
    if !holds_quota {
        return;
    }
    let owner = AGY_CLIENT_LOGIN_OWNER
        .lock()
        .map(|owner| owner.clone())
        .unwrap_or_default();
    if owner != *current {
        store.invalidate(key);
    }
}

/// 这个键的查询要不要排队。只有慢查询串行（Claude 账号的锁在它自己的取数函数里），
/// 其余靠界面的查询库去重。
pub(super) async fn serial_gate(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    agy_login: &AgyLogin,
) -> Option<&'static tokio::sync::Mutex<()>> {
    match key {
        QuotaSourceKey::Account {
            service: QuotaAccountService::Workbuddy,
            ..
        } => Some(&WORKBUDDY_GATE),
        _ if is_agy(key) => {
            let account_id = match key {
                QuotaSourceKey::Account { account_id, .. } => Some(account_id.as_str()),
                _ => None,
            };
            // 只给快照的号（不是 agy 当前登录、或网关在用）不起 agy，不用排队
            app.try_state::<crate::commands::AgyAccountState>()?;
            crate::commands::agy_queries_live(account_id, agy_login.account())
                .await
                .then_some(&AGY_LIVE_GATE)
        }
        _ => None,
    }
}

pub(super) fn missing_state(name: &str) -> String {
    format!("{name} state is unavailable")
}

/// 应用状态没注册：程序内部的问题，重试也一样。
fn no_state(name: &str) -> QuotaFetchError {
    QuotaFetchError::config(missing_state(name))
}

/// 按来源键分派到对应的取数函数。每种键、每家账号服务都要在这里有一条。
pub(super) async fn fetch(
    app: &tauri::AppHandle,
    request: &QuotaRequest,
    agy_login: &AgyLogin,
) -> Result<Fetched, QuotaFetchError> {
    use crate::commands;

    match &request.key {
        QuotaSourceKey::ClientLogin { app: app_type } => match app_type {
            AppType::Agy => fetch_agy(app, None, agy_login).await,
            AppType::GrokBuild => {
                let xai = app.try_state::<commands::XaiOAuthState>();
                commands::query_grokbuild_quota_with_managed_fallback(
                    xai.as_deref(),
                    request.with_plan,
                )
                .await
                .map(Fetched::from)
            }
            _ => crate::services::subscription::get_subscription_quota(app_type.as_str())
                .await
                .map(Fetched::from),
        },
        QuotaSourceKey::Account {
            service,
            account_id,
        } => match service {
            QuotaAccountService::Codex => {
                let state = app
                    .try_state::<commands::CodexOAuthState>()
                    .ok_or_else(|| no_state("Codex OAuth"))?;
                commands::query_codex_oauth_quota_for(&state.0, account_id)
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Claude => {
                let found = crate::services::subscription::get_claude_account_quota(
                    crate::config::get_app_config_dir(),
                    account_id.clone(),
                )
                .await?;
                Ok(Fetched {
                    claude_plan: found.plan,
                    ..Fetched::from(found.quota)
                })
            }
            QuotaAccountService::Xai => {
                let state = app
                    .try_state::<commands::XaiOAuthState>()
                    .ok_or_else(|| no_state("xAI OAuth"))?;
                commands::query_xai_oauth_quota_for(
                    &state,
                    Some(account_id.clone()),
                    request.with_plan,
                )
                .await
                .map(Fetched::from)
            }
            QuotaAccountService::Agy => fetch_agy(app, Some(account_id), agy_login).await,
            QuotaAccountService::Copilot => {
                let state = app
                    .try_state::<commands::CopilotAuthState>()
                    .ok_or_else(|| no_state("Copilot"))?;
                fetch_copilot(&state, Some(account_id))
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Kimi => {
                let state = app
                    .try_state::<crate::services::kimi_oauth::KimiOAuthManager>()
                    .ok_or_else(|| no_state("Kimi OAuth"))?;
                state.quota(account_id).await.map(Fetched::from)
            }
            QuotaAccountService::Codebuddy => {
                let state = app
                    .try_state::<commands::CodebuddyAccountState>()
                    .ok_or_else(|| no_state("CodeBuddy"))?;
                state
                    .0
                    .quota(account_id, request.lang.as_deref().unwrap_or("zh"))
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Workbuddy => {
                let state = app
                    .try_state::<commands::WorkBuddyAccountState>()
                    .ok_or_else(|| no_state("WorkBuddy"))?;
                workbuddy_quota_with(std::sync::Arc::clone(&state.0), account_id, || {
                    last_known(app, &request.key)
                })
                .await
                .map(Fetched::from)
            }
        },
        QuotaSourceKey::Provider {
            app: app_type,
            provider_id,
        } => commands::query_usage_by_script(app, app_type, provider_id, request.source())
            .await
            .map(Fetched::from),
    }
}

/// WorkBuddy 账号的额度。查不到新的时给的「上次结果」由 `last_known` 给：仓库里这个键
/// 的那份（重启后由仓库从账号表装回），取数函数自己不读账号表。
pub(crate) async fn workbuddy_quota_with<L, Fut>(
    manager: std::sync::Arc<crate::services::workbuddy_account::WorkBuddyAccountManager>,
    account_id: &str,
    last_known: L,
) -> Result<crate::services::workbuddy_account::WorkBuddyQuota, QuotaFetchError>
where
    L: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<QuotaRaw>>,
{
    let last = last_known()
        .await
        .and_then(QuotaRaw::into_workbuddy)
        .and_then(|quota| quota.snapshot);
    crate::services::workbuddy_account::account_quota(manager, account_id.to_string(), last).await
}

/// 落盘的上一次结果：只有 Antigravity、WorkBuddy 的账号表里各存着每个号最后一次查到的
/// 额度（只有当前登着的号能实时查）。仓库不落盘，重启后由 `super::refresh::last_known`
/// 经这里读回来。**读账号表里那份额度的只有这一处**——命令、托盘、取数函数都从仓库拿。
///
/// 读回来的带着「现在查不了」的类别：它是以前查到的，不算这一次的查询结果。
pub(super) async fn load_persisted(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
) -> Option<QuotaRaw> {
    let QuotaSourceKey::Account {
        service,
        account_id,
    } = key
    else {
        return None;
    };
    match service {
        QuotaAccountService::Agy => {
            let accounts = app.try_state::<crate::commands::AgyAccountState>()?;
            let quota = accounts.0.persisted_quota(account_id).await?;
            Some(quota.unavailable().into())
        }
        QuotaAccountService::Workbuddy => {
            use crate::services::workbuddy_account::{self, QuotaUnavailable, WorkBuddyQuota};
            let state = app.try_state::<crate::commands::WorkBuddyAccountState>()?;
            let snapshot = workbuddy_account::persisted_quota(
                std::sync::Arc::clone(&state.0),
                account_id.clone(),
            )
            .await?;
            Some(
                WorkBuddyQuota {
                    snapshot: Some(snapshot),
                    current: false,
                    unavailable: Some(QuotaUnavailable::NotCurrent),
                    error: None,
                }
                .into(),
            )
        }
        QuotaAccountService::Codex
        | QuotaAccountService::Claude
        | QuotaAccountService::Xai
        | QuotaAccountService::Copilot
        | QuotaAccountService::Kimi
        | QuotaAccountService::Codebuddy => None,
    }
}

/// 查一个 GitHub 账号的 Copilot 用量；不指定账号就是授权中心的默认账号。卡片、授权中心、
/// 托盘按账号键刷新时走这里，脚本查询路径替存着 Copilot 用量模板的卡查时也是这一次取数。
pub(crate) async fn fetch_copilot(
    state: &crate::commands::CopilotAuthState,
    account_id: Option<&str>,
) -> Result<CopilotQuota, QuotaFetchError> {
    let auth_manager = state.0.read().await;
    let usage = match account_id {
        Some(account_id) => auth_manager.fetch_usage_for_account(account_id).await,
        None => auth_manager.fetch_usage().await,
    };
    match usage {
        Ok(usage) => Ok(CopilotQuota::fetched(usage)),
        Err(error) => {
            // 没指定账号、授权中心里也没有 GitHub 账号时 `fetch_usage` 同样报令牌无效：
            // 那是没登录，不是登录过期
            let signed_out =
                account_id.is_none() && auth_manager.resolve_default_account_id().await.is_none();
            let kind = if signed_out {
                QuotaFailureKind::NoCredentials
            } else {
                copilot_usage_failure(&error)
            };
            Err(QuotaFetchError::new(kind, error.to_string()))
        }
    }
}

/// Copilot 额度没查到时归哪一类：连不上是瞬时；没有这个账号是没登录；GitHub 拒了令牌是
/// 登录过期；其余按上游状态码或配置错误算。
fn copilot_usage_failure(error: &CopilotAuthError) -> QuotaFailureKind {
    match error {
        CopilotAuthError::NetworkError(_) => QuotaFailureKind::Transient,
        CopilotAuthError::UsageRequestFailed { status, .. } => {
            QuotaFailureKind::from_http_status(*status)
        }
        CopilotAuthError::AccountNotFound(_)
        | CopilotAuthError::DeviceFlowNotStarted
        | CopilotAuthError::AuthorizationPending => QuotaFailureKind::NoCredentials,
        CopilotAuthError::GitHubTokenInvalid
        | CopilotAuthError::ModelsUnauthorized
        | CopilotAuthError::AccessDenied
        | CopilotAuthError::ExpiredToken => QuotaFailureKind::LoginExpired,
        CopilotAuthError::CopilotTokenFetchFailed(_)
        | CopilotAuthError::ParseError(_)
        | CopilotAuthError::IoError(_)
        | CopilotAuthError::NoCopilotSubscription
        | CopilotAuthError::InvalidDomain(_) => QuotaFailureKind::ConfigError,
    }
}

/// Antigravity 的额度只来自 `agy -p /usage`。agy 现在登着的号实时查到的那份，客户端登录
/// 的键和它的账号键是同一份，两个键都写；不能切号的平台不按账号写。
async fn fetch_agy(
    app: &tauri::AppHandle,
    account_id: Option<&str>,
    login: &AgyLogin,
) -> Result<Fetched, QuotaFetchError> {
    let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
        return crate::services::subscription_agy::get_agy_subscription_quota()
            .await
            .map(Fetched::from);
    };
    let fetched =
        crate::commands::fetch_agy_quota(&accounts.0, account_id, login.account()).await?;
    let quota = match fetched.quota {
        crate::commands::AgyQuota::Live(quota) => quota,
        // 这个号现在查不了：给它最后一次查到的，从仓库拿（重启后由仓库从账号表装回）
        crate::commands::AgyQuota::LastKnown { account_id } => {
            let last = match account_id {
                Some(id) => {
                    let key = QuotaSourceKey::account(QuotaAccountService::Agy, &id);
                    last_known(app, &key)
                        .await
                        .and_then(QuotaRaw::into_subscription)
                }
                None => None,
            };
            crate::commands::AgyQuota::last_known(last)
        }
    };
    let also = match (account_id, &fetched.live_account) {
        (None, Some(current)) => vec![QuotaSourceKey::account(QuotaAccountService::Agy, current)],
        (Some(_), Some(_)) => vec![QuotaSourceKey::client_login(AppType::Agy)],
        (_, None) => Vec::new(),
    };
    Ok(Fetched {
        also,
        agy_live_account: fetched.live_account,
        ..Fetched::from(quota)
    })
}

/// 不能切号的平台查到的是 agy 自己的 `/usage`，不是哪个账号的：按客户端登录的键存。
pub(super) fn normalized(mut request: QuotaRequest) -> QuotaRequest {
    let agy_account = matches!(
        request.key,
        QuotaSourceKey::Account {
            service: QuotaAccountService::Agy,
            ..
        }
    );
    if agy_account && !crate::services::agy_account::keychain::supported() {
        request.key = QuotaSourceKey::client_login(AppType::Agy);
    }
    request
}

/// WorkBuddy 的额度只有当前登录的号能实时查，结果里带着「是不是当前登录」。没取数、给的
/// 是仓库里那份时，这个标记是查的时候盖的：之后换了号，它就不是当前登录了。
fn restamp_workbuddy(raw: &mut QuotaRaw, still_current: bool) {
    let QuotaRaw::Workbuddy(quota) = raw else {
        return;
    };
    if quota.current && !still_current {
        quota.current = false;
        quota.unavailable = Some(crate::services::workbuddy_account::QuotaUnavailable::NotCurrent);
    }
}

/// 没取数就给出的 WorkBuddy 快照：先按现在的登录重新盖一遍「是不是当前登录」
/// （只读本地登录状态，不连 WorkBuddy）。
pub(super) async fn restamp_reused_workbuddy(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    raw: &mut QuotaRaw,
) {
    let QuotaSourceKey::Account {
        service: QuotaAccountService::Workbuddy,
        account_id,
    } = key
    else {
        return;
    };
    if !matches!(raw, QuotaRaw::Workbuddy(quota) if quota.current) {
        return;
    }
    let Some(state) = app.try_state::<crate::commands::WorkBuddyAccountState>() else {
        return;
    };
    let still_current = crate::services::workbuddy_account::is_current_account(
        std::sync::Arc::clone(&state.0),
        account_id.clone(),
    )
    .await;
    restamp_workbuddy(raw, still_current);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::quota::failure::QuotaFailureKind;
    use crate::services::quota::refresh::{refresh_with, QuotaTrigger};
    use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
    use std::time::Duration;

    fn good(plan: &str) -> SubscriptionQuota {
        let mut quota = SubscriptionQuota::not_found("codex");
        quota.credential_status = CredentialStatus::Valid;
        quota.success = true;
        quota.plan_name = Some(plan.to_string());
        quota
    }

    fn failed(kind: QuotaFailureKind) -> SubscriptionQuota {
        let mut quota =
            SubscriptionQuota::error("codex", CredentialStatus::Valid, "boom".to_string());
        quota.failure_kind = Some(kind);
        quota
    }

    fn plan_of(raw: &QuotaRaw) -> Option<&str> {
        raw.as_subscription()?.plan_name.as_deref()
    }

    /// 客户端登录键的归属是进程里的一个全局：碰它的用例一个一个跑。
    static OWNER_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn owner_tests() -> std::sync::MutexGuard<'static, ()> {
        OWNER_TESTS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_owner(account: Option<&str>) {
        *AGY_CLIENT_LOGIN_OWNER.lock().unwrap() = account.map(str::to_string);
    }

    fn owner() -> Option<String> {
        AGY_CLIENT_LOGIN_OWNER.lock().unwrap().clone()
    }

    fn logged_in(account: Option<&str>) -> AgyLogin {
        AgyLogin::Current(account.map(str::to_string))
    }

    /// agy 换了登录：客户端登录键下那份上一个号的额度清掉；还是同一个号、查的是别的键、
    /// 登录读不出来时都不动。
    #[test]
    fn previous_logins_quota_is_dropped_once_agy_signs_in_as_someone_else() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let alice = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let seeded = || {
            let store = QuotaStore::new();
            store.seed(client_login.clone(), good("alice"));
            store.seed(alice.clone(), good("alice"));
            set_owner(Some("alice"));
            store
        };

        let store = seeded();
        drop_quota_of_previous_login(&store, &client_login, &logged_in(Some("alice")));
        assert!(store.contains(&client_login), "还是同一个号");

        drop_quota_of_previous_login(&store, &client_login, &logged_in(Some("bob")));
        assert!(!store.contains(&client_login), "换了号：上一个号的额度不留");
        assert!(store.contains(&alice), "账号键下那份还是 alice 自己的");

        let store = seeded();
        drop_quota_of_previous_login(&store, &client_login, &logged_in(None));
        assert!(!store.contains(&client_login), "登出了：同样不留");

        for unknown in [AgyLogin::Unreadable, AgyLogin::NotRead] {
            let store = seeded();
            drop_quota_of_previous_login(&store, &client_login, &unknown);
            assert!(
                store.contains(&client_login),
                "{unknown:?}：不知道换没换，不清"
            );
        }

        // 按账号查、别的应用的客户端登录：不归这里管
        let store = seeded();
        let claude = QuotaSourceKey::client_login(AppType::Claude);
        store.seed(claude.clone(), good("claude"));
        for key in [&alice, &claude] {
            drop_quota_of_previous_login(&store, key, &logged_in(Some("bob")));
            assert!(store.contains(key), "{key:?}");
        }
    }

    /// 条目里是失败占位（不是谁的额度）时不清：清了就丢掉「刚查过、没查到」的记录，agy
    /// 一直超时的时候失败节流失效，每次悬停都再起一次 agy。「给的是上次查到的」同样不清。
    #[test]
    fn failure_placeholders_survive_a_login_change() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let bob = logged_in(Some("bob"));

        // 从没查到过，agy 超时：条目是瞬时失败的占位，归属还是空的
        let store = QuotaStore::new();
        set_owner(None);
        store.seed_error(client_login.clone(), "agy /usage timed out");
        let attempted = store.get(&client_login).unwrap().last_attempt_at();
        drop_quota_of_previous_login(&store, &client_login, &bob);
        let entry = store.get(&client_login).expect("失败占位留着");
        assert_eq!(entry.last_attempt_at(), attempted, "那次尝试的时间也留着");

        // 确定性失败的占位、带着「查不了」的上次结果
        for raw in [
            failed(QuotaFailureKind::ConfigError),
            good("alice").unavailable(),
        ] {
            let store = QuotaStore::new();
            set_owner(Some("alice"));
            store.seed(client_login.clone(), raw);
            drop_quota_of_previous_login(&store, &client_login, &bob);
            assert!(store.contains(&client_login));
        }

        // 成功数据后面跟了一次瞬时失败：数据还是上一个号的额度，照清
        let store = QuotaStore::new();
        set_owner(Some("alice"));
        store.seed(client_login.clone(), good("alice"));
        store.seed_error(client_login.clone(), "timed out");
        drop_quota_of_previous_login(&store, &client_login, &bob);
        assert!(!store.contains(&client_login));
    }

    /// 客户端登录的键被清掉（切号、换卡）时归属一起清，只清 Antigravity 的。
    #[test]
    fn forgetting_the_agy_client_login_also_forgets_its_owner() {
        use crate::services::quota::forget_client_login;
        let _serial = owner_tests();
        let store = QuotaStore::new();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        store.seed(client_login.clone(), good("alice"));

        set_owner(Some("alice"));
        forget_client_login(&store, &AppType::Claude);
        assert_eq!(owner().as_deref(), Some("alice"), "别的应用不碰它");

        forget_client_login(&store, &AppType::Agy);
        assert!(!store.contains(&client_login));
        assert_eq!(owner(), None);
    }

    #[test]
    fn agy_login_is_only_known_when_it_was_read() {
        assert_eq!(logged_in(Some("alice")).account(), Some("alice"));
        assert_eq!(logged_in(None).account(), None);
        assert_eq!(AgyLogin::Unreadable.account(), None);
        assert_eq!(AgyLogin::NotRead.account(), None);
    }

    /// Antigravity：客户端登录键下那份额度归谁，只在这次结果确实写进那个键时才更新。
    /// 切号后第一次按账号查没查到（那个键没写），归属还是上一个号——下一次按客户端登录查
    /// 时才认得出那份额度是上一个号的。
    // 测试运行时是单线程的，这把锁只在碰全局归属的用例之间排队
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn agy_client_login_owner_follows_what_was_written_under_that_key() {
        let _serial = owner_tests();
        let client_login = QuotaSourceKey::client_login(AppType::Agy);
        let bob = QuotaSourceKey::account(QuotaAccountService::Agy, "bob");
        let fetch = |raw: SubscriptionQuota| {
            let also = vec![client_login.clone()];
            move || async move {
                Ok(Fetched {
                    also,
                    agy_live_account: Some("bob".to_string()),
                    ..Fetched::from(raw)
                })
            }
        };
        let store = QuotaStore::new();
        store.seed(client_login.clone(), good("alice"));
        set_owner(Some("alice"));
        let by_account = QuotaRequest::new(bob.clone());

        // 切到 bob 之后第一次按账号查，没查到：客户端登录的键没写，还是 alice 的
        let failed_first = refresh_with(
            &store,
            false,
            &by_account,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(failed(QuotaFailureKind::ConfigError)),
        )
        .await
        .unwrap();
        note_agy_client_login_owner(&failed_first.written, &failed_first.agy_live_account);
        assert_eq!(failed_first.written, vec![bob.clone()]);
        assert_eq!(owner().as_deref(), Some("alice"));
        assert_eq!(
            store.with_entry(&client_login, |e| plan_of(e.raw()).map(str::to_string)),
            Some(Some("alice".to_string()))
        );

        // 查到了：两个键都写，归属换成 bob
        let succeeded = refresh_with(
            &store,
            false,
            &by_account,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(good("bob")),
        )
        .await
        .unwrap();
        note_agy_client_login_owner(&succeeded.written, &succeeded.agy_live_account);
        assert_eq!(succeeded.written, vec![bob, client_login.clone()]);
        assert_eq!(owner().as_deref(), Some("bob"));

        // 不知道是哪个号查的（不能切号的平台）：写了就记成不知道
        note_agy_client_login_owner(&[client_login], &None);
        assert_eq!(owner(), None);
    }

    /// WorkBuddy：复用窗口里（或被策略拦下时）给出的快照，「是不是当前登录」按现在的登录
    /// 重新盖：换了号就不再标成当前登录，数据照给。
    #[test]
    fn reused_workbuddy_snapshot_is_restamped_with_the_current_login() {
        use crate::services::workbuddy_account::{QuotaUnavailable, WorkBuddyQuota};
        let snapshot = || {
            serde_json::from_value(serde_json::json!({
                "total": 10.0, "remaining": 4.0, "used": 6.0, "queriedAt": 1
            }))
            .expect("snapshot fixture")
        };
        let live = || {
            QuotaRaw::Workbuddy(WorkBuddyQuota {
                snapshot: Some(snapshot()),
                current: true,
                unavailable: None,
                error: None,
            })
        };
        let stamp = |mut raw: QuotaRaw, still_current| {
            restamp_workbuddy(&mut raw, still_current);
            match raw {
                QuotaRaw::Workbuddy(quota) => {
                    (quota.current, quota.unavailable, quota.snapshot.is_some())
                }
                other => panic!("unexpected shape: {other:?}"),
            }
        };
        assert_eq!(stamp(live(), true), (true, None, true), "还是当前号：原样");
        assert_eq!(
            stamp(live(), false),
            (false, Some(QuotaUnavailable::NotCurrent), true),
            "换了号：不再标成当前登录"
        );

        // 本来就不是当前号的、别的形状的结果都不动
        let not_current = QuotaRaw::Workbuddy(WorkBuddyQuota {
            snapshot: Some(snapshot()),
            current: false,
            unavailable: Some(QuotaUnavailable::NotRunning),
            error: None,
        });
        assert_eq!(
            stamp(not_current, false),
            (false, Some(QuotaUnavailable::NotRunning), true)
        );
        let mut other: QuotaRaw = good("pro").into();
        restamp_workbuddy(&mut other, false);
        assert_eq!(plan_of(&other), Some("pro"));
    }
}

#[cfg(test)]
mod copilot_usage_failure_tests {
    use super::copilot_usage_failure;
    use crate::proxy::providers::copilot_auth::CopilotAuthError;
    use crate::services::quota::QuotaFailureKind::{self, *};

    /// Copilot 额度没查到时的类别：只有连不上和上游 5xx / 429 是瞬时；没有账号是没登录，
    /// GitHub 拒了令牌是登录过期，其余是配置错误。
    #[test]
    fn copilot_usage_errors_map_to_their_failure_kind() {
        let http = |status| CopilotAuthError::UsageRequestFailed {
            status,
            body: String::new(),
        };
        let cases: Vec<(CopilotAuthError, QuotaFailureKind)> = vec![
            (CopilotAuthError::NetworkError("reset".into()), Transient),
            (http(500), Transient),
            (http(503), Transient),
            (http(429), Transient),
            (http(403), ConfigError),
            (http(404), ConfigError),
            (CopilotAuthError::GitHubTokenInvalid, LoginExpired),
            (CopilotAuthError::ModelsUnauthorized, LoginExpired),
            (CopilotAuthError::AccessDenied, LoginExpired),
            (CopilotAuthError::ExpiredToken, LoginExpired),
            (
                CopilotAuthError::AccountNotFound("gh".into()),
                NoCredentials,
            ),
            (CopilotAuthError::DeviceFlowNotStarted, NoCredentials),
            (CopilotAuthError::AuthorizationPending, NoCredentials),
            (CopilotAuthError::NoCopilotSubscription, ConfigError),
            (CopilotAuthError::ParseError("bad json".into()), ConfigError),
            (CopilotAuthError::IoError("disk".into()), ConfigError),
            (CopilotAuthError::InvalidDomain("x".into()), ConfigError),
            (
                CopilotAuthError::CopilotTokenFetchFailed("HTTP 500".into()),
                ConfigError,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(copilot_usage_failure(&error), expected, "{error:?}");
        }
    }

    /// 授权中心里没有 GitHub 账号：Copilot 反代卡查不了是「没登录」，不是登录过期或
    /// 瞬时失败；指定的账号不在授权中心里同理。都不发请求。
    #[tokio::test]
    async fn copilot_usage_without_an_account_is_no_credentials() {
        use crate::commands::CopilotAuthState;
        use crate::proxy::providers::copilot_auth::CopilotAuthManager;

        let dir = tempfile::tempdir().expect("temp dir");
        let state = CopilotAuthState(std::sync::Arc::new(tokio::sync::RwLock::new(
            CopilotAuthManager::new(dir.path().to_path_buf()),
        )));
        for account in [None, Some("missing")] {
            let error = super::fetch_copilot(&state, account)
                .await
                .expect_err("no account to query");
            assert_eq!(error.kind, NoCredentials, "{account:?}: {error}");
        }
    }
}
