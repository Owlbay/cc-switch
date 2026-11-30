//! 统一刷新入口：额度什么时候真的去查、查到的结果怎么落仓库，只在这里决定。
//!
//! [`refresh`] 只做三件事：
//! - 策略：自动触发、且开了「只手动查询额度」时，官方账号的键不取数，直接给现有快照；
//! - 时效：快照比 `max_age` 新就直接给它；
//! - 强制：`max_age` 为零时绕过时效（手动刷新同时绕过策略）。
//!
//! 取数本身仍是各服务现有的函数，按来源键分派（[`fetch`]）。结果先写仓库，再发
//! `usage-cache-updated` 事件，再合并刷新托盘。各额度命令、托盘悬停、托盘面板都从这里走；
//! `tests::quota_is_written_only_through_refresh` 守着“别处不直接写仓库”。

use std::future::Future;
use std::time::Duration;

use serde::Deserialize;
use tauri::{Emitter, Manager};

use super::failure::{classify, QuotaFailureKind};
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::store::{QuotaEntry, QuotaRaw, QuotaShape, QuotaStore};
use crate::app_config::AppType;
use crate::services::claude_account::AccountPlan;
use crate::store::AppState;

/// 托盘悬停刷新的最小间隔：这么短的时间里查过就不再查。
pub const TRAY_HOVER_MAX_AGE: Duration = Duration::from_secs(10);
/// 界面上的 Antigravity 额度查询在这么短的时间里重复时直接用上一次 `/usage` 的结果，
/// 免得接连起好几个 agy。
const AGY_INTERACTIVE_MAX_AGE: Duration = Duration::from_secs(20);
/// 托盘替 agy 当前登录的号查额度时，这么久内查过就不再起 agy（`/usage` 要启动 agy，七八秒）。
const AGY_TRAY_MAX_AGE: Duration = Duration::from_secs(5 * 60);
/// CodeBuddy、WorkBuddy 账号查过之后这么久内直接用上一次的结果（手动刷新除外）。
const BUDDY_MAX_AGE: Duration = Duration::from_secs(5 * 60);
/// 没查到的结果最多复用这么久：挡住并发和悬停反复触发，又不至于把失败卡太久。
const FAILURE_MAX_AGE: Duration = Duration::from_secs(20);

/// 一次刷新是谁发起的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaTrigger {
    /// 自己发起的：挂载、定时、窗口聚焦、托盘悬停、托盘面板弹出
    Auto,
    /// 用户点了刷新
    Manual,
}

/// 一次刷新要查谁，以及取数时用得上的附带信息。
#[derive(Debug, Clone)]
pub struct QuotaRequest {
    pub key: QuotaSourceKey,
    /// 替哪张供应商卡查的（应用、供应商 id）：事件里带上，界面按卡片缓存的脚本结果跟着更新
    pub card: Option<(AppType, String)>,
    /// 顺带查套餐名（多一次请求）：授权中心的账号行要显示，托盘不用
    pub with_plan: bool,
    /// 套餐名用哪种语言（CodeBuddy）
    pub lang: Option<String>,
}

impl QuotaRequest {
    pub fn new(key: QuotaSourceKey) -> Self {
        Self {
            key,
            card: None,
            with_plan: false,
            lang: None,
        }
    }

    pub fn for_card(mut self, app: AppType, provider_id: impl Into<String>) -> Self {
        self.card = Some((app, provider_id.into()));
        self
    }

    pub fn with_plan(mut self) -> Self {
        self.with_plan = true;
        self
    }

    pub fn lang(mut self, lang: Option<String>) -> Self {
        self.lang = lang;
        self
    }
}

impl From<QuotaSourceKey> for QuotaRequest {
    fn from(key: QuotaSourceKey) -> Self {
        Self::new(key)
    }
}

/// 取数处给出的一次结果。
pub(crate) struct Fetched {
    pub raw: QuotaRaw,
    /// 同一份结果还属于这些键（agy 当前登录的号：客户端登录的键和它的账号键是同一份）
    pub also: Vec<QuotaSourceKey>,
    /// Claude 账号凭据里记的套餐，随结果带回给命令
    pub claude_plan: Option<AccountPlan>,
}

impl<T: Into<QuotaRaw>> From<T> for Fetched {
    fn from(raw: T) -> Self {
        Self {
            raw: raw.into(),
            also: Vec::new(),
            claude_plan: None,
        }
    }
}

/// 一次刷新的结果。
#[derive(Debug, Clone)]
pub struct Refreshed {
    /// 取了数就是这次取到的那份（带失败类别）；没取数就是仓库里现在该展示的那份，
    /// 仓库里也没有时是一份对应形状的空结果。
    pub raw: QuotaRaw,
    /// 这次有没有真的去取数
    pub fetched: bool,
    /// 这次写了仓库里的哪些键
    pub written: Vec<QuotaSourceKey>,
    pub claude_plan: Option<AccountPlan>,
}

impl Refreshed {
    fn existing(store: &QuotaStore, key: &QuotaSourceKey) -> Self {
        let raw = store
            .with_entry(key, |entry| entry.shown().cloned())
            .flatten()
            .unwrap_or_else(|| QuotaRaw::absent(key.shape()));
        Self {
            raw,
            fetched: false,
            written: Vec::new(),
            claude_plan: None,
        }
    }
}

/// 界面发起的查询对这个键用多长的时效：手动刷新一律为零；自动的只有慢查询（Antigravity
/// 要起 agy）和 CodeBuddy / WorkBuddy 有复用窗口，其余每次都查（界面自己按间隔发起）。
pub fn interactive_max_age(key: &QuotaSourceKey, trigger: QuotaTrigger) -> Duration {
    if trigger == QuotaTrigger::Manual {
        return Duration::ZERO;
    }
    match key {
        QuotaSourceKey::ClientLogin { app } if *app == AppType::Agy => AGY_INTERACTIVE_MAX_AGE,
        QuotaSourceKey::ClientLogin { .. } | QuotaSourceKey::Provider { .. } => Duration::ZERO,
        QuotaSourceKey::Account { service, .. } => match service {
            QuotaAccountService::Agy => AGY_INTERACTIVE_MAX_AGE,
            QuotaAccountService::Codebuddy | QuotaAccountService::Workbuddy => BUDDY_MAX_AGE,
            QuotaAccountService::Codex
            | QuotaAccountService::Claude
            | QuotaAccountService::Xai
            | QuotaAccountService::Copilot
            | QuotaAccountService::Kimi => Duration::ZERO,
        },
    }
}

/// 托盘悬停对这个键用多长的时效：Antigravity 5 分钟，其余就是悬停的最小间隔。
pub fn tray_max_age(key: &QuotaSourceKey) -> Duration {
    if is_agy(key) {
        AGY_TRAY_MAX_AGE
    } else {
        TRAY_HOVER_MAX_AGE
    }
}

fn is_agy(key: &QuotaSourceKey) -> bool {
    match key {
        QuotaSourceKey::ClientLogin { app } => *app == AppType::Agy,
        QuotaSourceKey::Account { service, .. } => *service == QuotaAccountService::Agy,
        QuotaSourceKey::Provider { .. } => false,
    }
}

/// 只读现有快照，不取数。
pub fn read(store: &QuotaStore, key: &QuotaSourceKey) -> Option<QuotaEntry> {
    store.get(key)
}

/// 「只手动查询额度」拦不拦这次刷新：只拦自动触发的官方账号查询；第三方余额 / 套餐 /
/// 脚本不是官方账号，照常刷新。
fn blocked_by_policy(key: &QuotaSourceKey, trigger: QuotaTrigger, manual_only: bool) -> bool {
    trigger == QuotaTrigger::Auto && manual_only && key.is_official_account()
}

/// 仓库里的快照还够不够新。成功的结果在 `max_age` 内算新；没查到的结果最多复用
/// [`FAILURE_MAX_AGE`]。`max_age` 为零时什么都不算新。
///
/// 「这个号现在查不了」的结果从不算新：再问一次只是读它上次查到的（不起 agy、不连
/// WorkBuddy），而它一旦变成当前登录的号（切了号、客户端开起来了），下一次就该真的去查。
fn is_fresh(entry: &QuotaEntry, max_age: Duration, now: i64) -> bool {
    let limit = match entry.failure() {
        None => max_age,
        Some(QuotaFailureKind::Unavailable) => Duration::ZERO,
        Some(_) => max_age.min(FAILURE_MAX_AGE),
    };
    let age = now.saturating_sub(entry.last_attempt_at());
    age >= 0 && (age as u128) < limit.as_millis()
}

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 这次刷新不用取数时给出的结果：被策略拦下，或者快照还够新。
fn reusable(
    store: &QuotaStore,
    manual_only: bool,
    key: &QuotaSourceKey,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Option<Refreshed> {
    let fresh = || {
        store
            .with_entry(key, |entry| is_fresh(entry, max_age, now_millis()))
            .unwrap_or(false)
    };
    (blocked_by_policy(key, trigger, manual_only) || fresh())
        .then(|| Refreshed::existing(store, key))
}

/// 刷新入口的核心（不碰应用句柄，方便测试）：策略、时效、强制、取数、写仓库。
///
/// `gate` 是慢查询的串行锁：排到之后先再看一眼时效，前一个请求刚查完就直接用它的结果，
/// 不另查一次。取数报错（传输层失败）在仓库里记一次瞬时失败后原样返回 `Err`。
pub(crate) async fn refresh_with<F, Fut>(
    store: &QuotaStore,
    manual_only: bool,
    key: &QuotaSourceKey,
    max_age: Duration,
    trigger: QuotaTrigger,
    gate: Option<&tokio::sync::Mutex<()>>,
    fetch: F,
) -> Result<Refreshed, String>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Fetched, String>>,
{
    if let Some(existing) = reusable(store, manual_only, key, max_age, trigger) {
        return Ok(existing);
    }
    let _serial = match gate {
        Some(gate) => {
            let guard = gate.lock().await;
            if let Some(existing) = reusable(store, manual_only, key, max_age, trigger) {
                return Ok(existing);
            }
            Some(guard)
        }
        None => None,
    };

    match fetch().await {
        Ok(fetched) => {
            let raw = fetched.raw.stamped();
            let mut written = vec![key.clone()];
            store.put(key.clone(), raw.clone());
            // 只有真的查到了才算别的键的结果
            if classify(&raw).is_none() {
                for sibling in fetched.also {
                    store.put(sibling.clone(), raw.clone());
                    written.push(sibling);
                }
            }
            Ok(Refreshed {
                raw,
                fetched: true,
                written,
                claude_plan: fetched.claude_plan,
            })
        }
        Err(message) => {
            store.put_error(key.clone(), &message);
            Err(message)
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

/// agy 换了登录之后，客户端登录的键下那份额度是上一个号的：清掉，不拿来复用也不再显示。
async fn drop_agy_quota_of_previous_login(
    app: &tauri::AppHandle,
    store: &QuotaStore,
    key: &QuotaSourceKey,
) {
    let client_login = matches!(key, QuotaSourceKey::ClientLogin { app } if *app == AppType::Agy);
    // 「查不了、给的是上次查到的」那种本来就不复用，每次都会重读，不用清
    let live_result = store
        .with_entry(key, |entry| {
            entry.failure() != Some(QuotaFailureKind::Unavailable)
        })
        .unwrap_or(false);
    if !client_login || !live_result || !crate::services::agy_account::keychain::supported() {
        return;
    }
    let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
        return;
    };
    let current = accounts.0.current_account_id().await;
    let owner = AGY_CLIENT_LOGIN_OWNER
        .lock()
        .map(|owner| owner.clone())
        .unwrap_or_default();
    if owner != current {
        store.invalidate(key);
    }
}

/// 这个键的查询要不要排队。只有慢查询串行（Claude 账号的锁在它自己的取数函数里），
/// 其余靠界面的查询库去重。
async fn serial_gate(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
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
            let accounts = app.try_state::<crate::commands::AgyAccountState>()?;
            crate::commands::agy_queries_live(&accounts.0, account_id)
                .await
                .then_some(&AGY_LIVE_GATE)
        }
        _ => None,
    }
}

fn missing_state(name: &str) -> String {
    format!("{name} state is unavailable")
}

/// 按来源键分派到对应的取数函数。每种键、每家账号服务都要在这里有一条。
async fn fetch(app: &tauri::AppHandle, request: &QuotaRequest) -> Result<Fetched, String> {
    use crate::commands;

    match &request.key {
        QuotaSourceKey::ClientLogin { app: app_type } => match app_type {
            AppType::Agy => fetch_agy(app, None).await,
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
                    .ok_or_else(|| missing_state("Codex OAuth"))?;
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
                    .ok_or_else(|| missing_state("xAI OAuth"))?;
                commands::query_xai_oauth_quota_for(
                    &state,
                    Some(account_id.clone()),
                    request.with_plan,
                )
                .await
                .map(Fetched::from)
            }
            QuotaAccountService::Agy => fetch_agy(app, Some(account_id)).await,
            QuotaAccountService::Copilot => {
                let state = app
                    .try_state::<commands::CopilotAuthState>()
                    .ok_or_else(|| missing_state("Copilot"))?;
                commands::copilot_account_usage(&state, Some(account_id))
                    .await
                    .map(Fetched::from)
            }
            QuotaAccountService::Kimi => {
                let state = app
                    .try_state::<crate::services::kimi_oauth::KimiOAuthManager>()
                    .ok_or_else(|| missing_state("Kimi OAuth"))?;
                state.quota(account_id).await.map(Fetched::from)
            }
            QuotaAccountService::Codebuddy => {
                let state = app
                    .try_state::<commands::CodebuddyAccountState>()
                    .ok_or_else(|| missing_state("CodeBuddy"))?;
                state
                    .0
                    .quota(account_id, request.lang.as_deref().unwrap_or("zh"))
                    .await
                    .map(Fetched::from)
                    .map_err(|error| error.to_string())
            }
            QuotaAccountService::Workbuddy => {
                let state = app
                    .try_state::<commands::WorkBuddyAccountState>()
                    .ok_or_else(|| missing_state("WorkBuddy"))?;
                crate::services::workbuddy_account::account_quota(
                    std::sync::Arc::clone(&state.0),
                    account_id.clone(),
                )
                .await
                .map(Fetched::from)
                .map_err(|error| error.to_string())
            }
        },
        QuotaSourceKey::Provider {
            app: app_type,
            provider_id,
        } => commands::query_usage_by_script(app, app_type, provider_id)
            .await
            .map(Fetched::from),
    }
}

/// Antigravity 的额度只来自 `agy -p /usage`。agy 现在登着的号实时查到的那份，客户端登录
/// 的键和它的账号键是同一份，两个键都写；不能切号的平台不按账号写。
async fn fetch_agy(app: &tauri::AppHandle, account_id: Option<&str>) -> Result<Fetched, String> {
    let Some(accounts) = app.try_state::<crate::commands::AgyAccountState>() else {
        return crate::services::subscription_agy::get_agy_subscription_quota()
            .await
            .map(Fetched::from);
    };
    let fetched = crate::commands::fetch_agy_quota(&accounts.0, account_id).await?;
    // 这次会写到客户端登录的键下：记下是替哪个号查的
    if account_id.is_none() || fetched.live_account.is_some() {
        if let Ok(mut owner) = AGY_CLIENT_LOGIN_OWNER.lock() {
            owner.clone_from(&fetched.live_account);
        }
    }
    let also = match (account_id, fetched.live_account) {
        (None, Some(current)) => vec![QuotaSourceKey::account(QuotaAccountService::Agy, current)],
        (Some(_), Some(_)) => vec![QuotaSourceKey::client_login(AppType::Agy)],
        (_, None) => Vec::new(),
    };
    Ok(Fetched {
        also,
        ..Fetched::from(fetched.quota)
    })
}

/// 不能切号的平台查到的是 agy 自己的 `/usage`，不是哪个账号的：按客户端登录的键存。
fn normalized(mut request: QuotaRequest) -> QuotaRequest {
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

fn shape_name(shape: QuotaShape) -> &'static str {
    match shape {
        QuotaShape::Subscription => "subscription",
        QuotaShape::Script => "script",
        QuotaShape::Codebuddy => "codebuddy",
        QuotaShape::Workbuddy => "workbuddy",
    }
}

/// 通知界面：仓库里这个键有了新结果（`useUsageCacheBridge` 按键同步到它的查询缓存）。
/// 脚本形状的结果界面按（应用，供应商）缓存，所以带上是替哪张卡查的。
fn emit_updated(
    app: &tauri::AppHandle,
    key: &QuotaSourceKey,
    card: Option<&(AppType, String)>,
    raw: &QuotaRaw,
) {
    let card = card.cloned().or_else(|| match key {
        QuotaSourceKey::Provider { app, provider_id } => Some((app.clone(), provider_id.clone())),
        _ => None,
    });
    let payload = serde_json::json!({
        "kind": shape_name(raw.shape()),
        "key": key,
        "appType": card.as_ref().map(|(app, _)| app.as_str()),
        "providerId": card.as_ref().map(|(_, provider_id)| provider_id),
        "data": raw.to_json(),
    });
    if let Err(e) = app.emit("usage-cache-updated", payload) {
        log::error!("emit usage-cache-updated 失败: {e}");
    }
}

/// 刷新一个来源的额度。
///
/// - `trigger` 为自动、且开了「只手动查询额度」时，官方账号的键不取数，返回现有快照；
/// - 快照比 `max_age` 新就直接返回它；`max_age` 为零每次都查；
/// - 取了数：先写仓库，再发 `usage-cache-updated`，再合并刷新托盘。
///
/// `Err` 是取数的传输层失败（网络、超时）：仓库里记一次瞬时失败，不发事件——界面的查询
/// 以 reject 保留上次的结果，事件会把它盲写掉。
pub async fn refresh(
    app: &tauri::AppHandle,
    request: impl Into<QuotaRequest>,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Result<Refreshed, String> {
    let request = normalized(request.into());
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| missing_state("App"))?;
    let manual_only = crate::settings::get_settings().official_quota_manual_only;
    // 被策略拦下的先放行：下面两步都要读 agy 的登录（钥匙串）
    if blocked_by_policy(&request.key, trigger, manual_only) {
        return Ok(Refreshed::existing(&state.quota_store, &request.key));
    }
    drop_agy_quota_of_previous_login(app, &state.quota_store, &request.key).await;
    if let Some(existing) = reusable(
        &state.quota_store,
        manual_only,
        &request.key,
        max_age,
        trigger,
    ) {
        return Ok(existing);
    }
    let gate = serial_gate(app, &request.key).await;
    let outcome = refresh_with(
        &state.quota_store,
        manual_only,
        &request.key,
        max_age,
        trigger,
        gate,
        || fetch(app, &request),
    )
    .await;
    match &outcome {
        Ok(refreshed) if refreshed.fetched => {
            for key in &refreshed.written {
                emit_updated(app, key, request.card.as_ref(), &refreshed.raw);
            }
            crate::tray::schedule_tray_refresh(app);
        }
        Ok(_) => {}
        Err(_) => crate::tray::schedule_tray_refresh(app),
    }
    outcome
}

/// 界面上的额度命令用的刷新：时效按键取（见 [`interactive_max_age`]）。没带 `trigger` 的
/// 调用按手动算——宁可多查一次，也不让用户点的刷新被策略或复用窗口吞掉。
pub async fn refresh_interactive(
    app: &tauri::AppHandle,
    request: impl Into<QuotaRequest>,
    trigger: Option<QuotaTrigger>,
) -> Result<Refreshed, String> {
    let request = normalized(request.into());
    let trigger = trigger.unwrap_or(QuotaTrigger::Manual);
    let max_age = interactive_max_age(&request.key, trigger);
    refresh(app, request, max_age, trigger).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::UsageResult;
    use crate::services::quota::failure::KEEP_LAST_GOOD_MS;
    use crate::services::quota::QuotaFailureKind;
    use crate::services::subscription::{CredentialStatus, SubscriptionQuota};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MINUTE: Duration = Duration::from_secs(60);

    fn official() -> QuotaSourceKey {
        QuotaSourceKey::account(QuotaAccountService::Codex, "acct")
    }

    fn third_party() -> QuotaSourceKey {
        QuotaSourceKey::provider(AppType::Claude, "relay")
    }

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

    fn script(success: bool) -> UsageResult {
        UsageResult {
            failure_kind: None,
            success,
            data: None,
            error: None,
        }
    }

    fn plan_of(raw: &QuotaRaw) -> Option<&str> {
        raw.as_subscription()?.plan_name.as_deref()
    }

    /// 取数函数：数一数被调了几次，每次给出 `result`。
    struct Fetcher {
        calls: AtomicUsize,
    }

    impl Fetcher {
        fn new() -> Self {
            Self {
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        async fn run(
            &self,
            store: &QuotaStore,
            manual_only: bool,
            key: &QuotaSourceKey,
            max_age: Duration,
            trigger: QuotaTrigger,
            result: Result<QuotaRaw, String>,
        ) -> Result<Refreshed, String> {
            refresh_with(store, manual_only, key, max_age, trigger, None, || async {
                self.calls.fetch_add(1, Ordering::SeqCst);
                result.map(Fetched::from)
            })
            .await
        }
    }

    /// 策略：自动触发 + 只手动 + 官方键 → 不取数，返回现有快照（没有快照时是一份空结果）。
    #[tokio::test]
    async fn manual_only_blocks_automatic_refresh_of_official_keys() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = official();

        let empty = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!empty.fetched && empty.written.is_empty());
        assert!(!empty.raw.success(), "没有快照时不编造额度");
        assert!(!store.contains(&key), "策略拦下的刷新不写仓库");

        store.put(key.clone(), good("cached"));
        let cached = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!cached.fetched);
        assert_eq!(plan_of(&cached.raw), Some("cached"), "已有缓存照常给出");
        assert_eq!(fetcher.calls(), 0);

        // 客户端自己的登录也是官方账号
        let client = QuotaSourceKey::client_login(AppType::Claude);
        let blocked = fetcher
            .run(
                &store,
                true,
                &client,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!blocked.fetched);
        assert_eq!(fetcher.calls(), 0);
    }

    /// 策略只拦自动触发的官方键：手动刷新照查，第三方余额 / 脚本不受影响，没开开关时都查。
    #[tokio::test]
    async fn policy_leaves_manual_refresh_and_third_party_keys_alone() {
        let cases = [
            ("手动刷新官方键", true, official(), QuotaTrigger::Manual),
            ("自动刷新第三方键", true, third_party(), QuotaTrigger::Auto),
            (
                "手动刷新第三方键",
                true,
                third_party(),
                QuotaTrigger::Manual,
            ),
            (
                "没开只手动：自动刷新官方键",
                false,
                official(),
                QuotaTrigger::Auto,
            ),
        ];
        for (name, manual_only, key, trigger) in cases {
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let raw: QuotaRaw = match key.shape() {
                QuotaShape::Script => script(true).into(),
                _ => good("new").into(),
            };
            let refreshed = fetcher
                .run(&store, manual_only, &key, Duration::ZERO, trigger, Ok(raw))
                .await
                .unwrap();
            assert!(refreshed.fetched, "{name}");
            assert_eq!(refreshed.written, vec![key.clone()], "{name}");
            assert_eq!(fetcher.calls(), 1, "{name}");
            assert!(store.contains(&key), "{name}");
        }
    }

    /// 时效：快照比 `max_age` 新就直接返回；过了、或 `max_age` 为零（强制）就重查。
    #[tokio::test]
    async fn snapshot_newer_than_max_age_is_reused_and_zero_forces_a_fetch() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = official();
        let now = now_millis();
        store.put_at(key.clone(), good("cached").into(), now - 30_000);

        let reused = fetcher
            .run(
                &store,
                false,
                &key,
                MINUTE,
                QuotaTrigger::Auto,
                Ok(good("new").into()),
            )
            .await
            .unwrap();
        assert!(!reused.fetched);
        assert_eq!(plan_of(&reused.raw), Some("cached"));
        assert_eq!(fetcher.calls(), 0);

        // 30 秒前查的，时效 20 秒：过期，重查
        let stale = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::from_secs(20),
                QuotaTrigger::Auto,
                Ok(good("newer").into()),
            )
            .await
            .unwrap();
        assert!(stale.fetched);
        assert_eq!(plan_of(&stale.raw), Some("newer"));
        assert_eq!(fetcher.calls(), 1);

        // 刚查过，但时效为零：强制重查
        let forced = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(good("forced").into()),
            )
            .await
            .unwrap();
        assert!(forced.fetched);
        assert_eq!(plan_of(&forced.raw), Some("forced"));
        assert_eq!(fetcher.calls(), 2);
        assert_eq!(
            store.with_entry(&key, |e| plan_of(e.raw()).map(str::to_string)),
            Some(Some("forced".to_string()))
        );
    }

    /// 没查到的结果最多复用 20 秒，时效再长也一样。
    #[test]
    fn failed_snapshots_are_reused_for_twenty_seconds_at_most() {
        let store = QuotaStore::new();
        let key = official();
        let entry_at = |raw: SubscriptionQuota, at| {
            store.put_at(key.clone(), raw.into(), at);
            store.get(&key).unwrap()
        };
        let five_minutes = 5 * MINUTE;

        let ok = entry_at(good("x"), 0);
        assert!(is_fresh(&ok, five_minutes, 299_999));
        assert!(!is_fresh(&ok, five_minutes, 300_000));
        assert!(!is_fresh(&ok, Duration::ZERO, 0), "时效为零什么都不算新");

        for kind in [
            QuotaFailureKind::LoginExpired,
            QuotaFailureKind::NoCredentials,
            QuotaFailureKind::ConfigError,
            QuotaFailureKind::Transient,
        ] {
            let failed = entry_at(failed(kind), 0);
            assert!(is_fresh(&failed, five_minutes, 19_999), "{kind:?}");
            assert!(!is_fresh(&failed, five_minutes, 20_000), "{kind:?}");
            assert!(
                !is_fresh(&failed, Duration::from_secs(10), 10_000),
                "{kind:?}：时效比 20 秒短时按时效"
            );
        }
    }

    /// 「这个号现在查不了」的结果从不复用：它变成当前登录的号之后，下一次就要真的去查。
    #[tokio::test]
    async fn unavailable_snapshots_are_never_reused() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        store.put(key.clone(), good("last").unavailable());
        assert!(!is_fresh(
            &store.get(&key).unwrap(),
            5 * MINUTE,
            now_millis()
        ));

        let refreshed = fetcher
            .run(
                &store,
                false,
                &key,
                5 * MINUTE,
                QuotaTrigger::Auto,
                Ok(good("live").into()),
            )
            .await
            .unwrap();
        assert!(refreshed.fetched);
        assert_eq!(plan_of(&refreshed.raw), Some("live"));
    }

    /// 失败不覆盖成功数据的时间戳：瞬时失败（结果或报错）只推进尝试时间，成功数据和它的
    /// 时间都留着；命令拿到的是这次的失败（界面自己决定要不要继续显示上一次的）。
    #[tokio::test]
    async fn transient_failures_record_the_attempt_without_touching_the_good_data() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = third_party();
        let now = now_millis();
        let success_at = now - 60_000;
        store.put_at(key.clone(), script(true).into(), success_at);

        let mut busy = script(false);
        busy.failure_kind = Some(QuotaFailureKind::Transient);
        let refreshed = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(busy.into()),
            )
            .await
            .unwrap();
        assert!(refreshed.fetched);
        assert!(!refreshed.raw.success(), "返回的是这次的失败");
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.last_success_at(), Some(success_at));
        assert!(entry.last_attempt_at() >= now);
        assert!(entry.raw().success(), "仓库里留着上一次成功的数据");

        // 取数报错：同样只记一次尝试，报错原样往上传
        let error = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Err("Network error: timed out".to_string()),
            )
            .await
            .unwrap_err();
        assert_eq!(error, "Network error: timed out");
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.last_success_at(), Some(success_at));
        assert!(entry.raw().success());
        assert!(entry.shown_at(success_at + KEEP_LAST_GOOD_MS - 1).is_some());
        assert!(entry.shown_at(success_at + KEEP_LAST_GOOD_MS).is_none());

        // 确定性失败覆盖旧数据
        fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(script(false).into()),
            )
            .await
            .unwrap();
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert!(!entry.raw().success());
        assert_eq!(entry.last_success_at(), Some(success_at));
    }

    /// 取到的结果带着归好的失败类别返回（随命令、随事件下发给界面）。
    #[tokio::test]
    async fn fetched_results_carry_their_failure_kind() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let expired = SubscriptionQuota::error("codex", CredentialStatus::Expired, "x".into());
        let refreshed = fetcher
            .run(
                &store,
                false,
                &official(),
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(expired.into()),
            )
            .await
            .unwrap();
        assert_eq!(
            refreshed.raw.as_subscription().unwrap().failure_kind,
            Some(QuotaFailureKind::LoginExpired)
        );
    }

    /// 同一份结果属于几个键（agy 当前登录）：查到了都写；没查到只记在被查的那个键上。
    #[tokio::test]
    async fn sibling_keys_get_the_result_only_when_it_succeeded() {
        let requested = QuotaSourceKey::client_login(AppType::Agy);
        let sibling = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let fetch = |raw: SubscriptionQuota| {
            let sibling = sibling.clone();
            move || async move {
                Ok(Fetched {
                    also: vec![sibling],
                    ..Fetched::from(raw)
                })
            }
        };

        let store = QuotaStore::new();
        let refreshed = refresh_with(
            &store,
            false,
            &requested,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(good("pro")),
        )
        .await
        .unwrap();
        assert_eq!(refreshed.written, vec![requested.clone(), sibling.clone()]);
        assert!(store.contains(&sibling));

        let store = QuotaStore::new();
        let refreshed = refresh_with(
            &store,
            false,
            &requested,
            Duration::ZERO,
            QuotaTrigger::Manual,
            None,
            fetch(failed(QuotaFailureKind::NoCredentials)),
        )
        .await
        .unwrap();
        assert_eq!(refreshed.written, vec![requested.clone()]);
        assert!(!store.contains(&sibling));
    }

    /// 慢查询串行：同时来的两个请求，后一个排到时前一个刚查完，直接用它的结果。
    #[tokio::test]
    async fn queued_slow_queries_reuse_the_result_fetched_ahead_of_them() {
        let store = QuotaStore::new();
        let gate = tokio::sync::Mutex::new(());
        let calls = AtomicUsize::new(0);
        let key = QuotaSourceKey::client_login(AppType::Agy);
        let query = || {
            refresh_with(
                &store,
                false,
                &key,
                Duration::from_secs(20),
                QuotaTrigger::Auto,
                Some(&gate),
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(Fetched::from(good("pro")))
                },
            )
        };
        let (first, second) = tokio::join!(query(), query());
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(first.fetched != second.fetched, "只有一个真的去查了");
        assert_eq!(plan_of(&first.raw), Some("pro"));
        assert_eq!(plan_of(&second.raw), Some("pro"));

        // 强制刷新不吃前一个的结果，但仍然排队
        let forced = refresh_with(
            &store,
            false,
            &key,
            Duration::ZERO,
            QuotaTrigger::Manual,
            Some(&gate),
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Fetched::from(good("pro")))
            },
        )
        .await
        .unwrap();
        assert!(forced.fetched);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// 各触发方的时效：手动一律为零；自动的只有 Antigravity 和 CodeBuddy / WorkBuddy 有复用
    /// 窗口；托盘悬停 10 秒，Antigravity 5 分钟。
    #[test]
    fn max_age_per_key_and_trigger() {
        let account = |service| QuotaSourceKey::account(service, "a");
        let cases = [
            (QuotaSourceKey::client_login(AppType::Claude), 0, 10),
            (QuotaSourceKey::client_login(AppType::Agy), 20, 300),
            (account(QuotaAccountService::Agy), 20, 300),
            (account(QuotaAccountService::Codex), 0, 10),
            (account(QuotaAccountService::Claude), 0, 10),
            (account(QuotaAccountService::Xai), 0, 10),
            (account(QuotaAccountService::Copilot), 0, 10),
            (account(QuotaAccountService::Kimi), 0, 10),
            (account(QuotaAccountService::Codebuddy), 300, 10),
            (account(QuotaAccountService::Workbuddy), 300, 10),
            (third_party(), 0, 10),
        ];
        for (key, interactive, tray) in cases {
            assert_eq!(
                interactive_max_age(&key, QuotaTrigger::Auto),
                Duration::from_secs(interactive),
                "{key:?}"
            );
            assert_eq!(
                interactive_max_age(&key, QuotaTrigger::Manual),
                Duration::ZERO,
                "{key:?}"
            );
            assert_eq!(tray_max_age(&key), Duration::from_secs(tray), "{key:?}");
        }
    }

    #[test]
    fn read_returns_the_snapshot_without_fetching() {
        let store = QuotaStore::new();
        let key = official();
        assert!(read(&store, &key).is_none());
        store.put(key.clone(), good("cached"));
        let entry = read(&store, &key).unwrap();
        assert_eq!(plan_of(entry.raw()), Some("cached"));
    }

    #[test]
    fn trigger_is_read_from_the_command_argument() {
        let parse = |text: &str| serde_json::from_str::<QuotaTrigger>(text).ok();
        assert_eq!(parse("\"auto\""), Some(QuotaTrigger::Auto));
        assert_eq!(parse("\"manual\""), Some(QuotaTrigger::Manual));
        assert_eq!(parse("\"force\""), None);
    }
}
