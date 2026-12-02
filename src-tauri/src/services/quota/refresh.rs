//! 统一刷新入口：额度什么时候真的去查、查到的结果怎么落仓库，只在这里决定。
//!
//! [`refresh`] 只做三件事：
//! - 策略：自动触发、且开了「只手动查询额度」时，查官方账号接口的请求不取数，直接给现有快照；
//! - 时效：快照比 `max_age` 新就直接给它；
//! - 强制：`max_age` 为零时绕过时效（手动刷新同时绕过策略）。
//!
//! 取数本身仍是各服务现有的函数，按来源键分派（`super::fetch`）。结果先写仓库，再发
//! `usage-cache-updated` 事件，再合并刷新托盘。各额度命令、托盘悬停、托盘面板都从这里走；
//! `tests::quota_is_written_only_through_refresh` 守着“别处不直接写仓库”。

use std::future::Future;
use std::time::Duration;

use serde::Deserialize;
use tauri::{Emitter, Manager};

use super::failure::{classify, QuotaFailureKind, QuotaFetchError};
use super::fetch::{
    drop_agy_quota_of_previous_login, fetch, fetch_agy_live, load_persisted, missing_state,
    normalized, note_agy_client_login_owner, restamp_reused_workbuddy, scoped_to_agy_login,
    serial_gate, AgyLogin, Fetched, AGY_LIVE_FAILURES,
};
use super::key::{QuotaAccountService, QuotaSourceKey};
use super::source::QuotaSource;
use super::store::{QuotaEntry, QuotaRaw, QuotaShape, QuotaStore};
use super::view::{view_for_key, QuotaPresentation};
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
pub(super) const FAILURE_MAX_AGE: Duration = Duration::from_secs(20);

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
    /// 这次查的是不是官方账号的接口（「只手动查询额度」只拦这种）。账号、客户端登录的键
    /// 一定是；按供应商存的键看来源解析给的结果（见 [`Self::official_api`]）
    official: bool,
    /// 没查到的结果也按 `max_age` 复用，不另套 [`FAILURE_MAX_AGE`]
    failures_wait_max_age: bool,
    /// 替一张卡查时它解析好的额度来源：脚本查询路径按它决定官方模板查哪个账号
    source: Option<QuotaSource>,
    /// 仓库里这个键下记着的失败不拿来复用（Antigravity：那次失败不是替 agy 现在这份登录
    /// 记的，见 `fetch::AgyLiveFailures`）
    cached_failures_stale: bool,
}

impl QuotaRequest {
    pub fn new(key: QuotaSourceKey) -> Self {
        let official = !matches!(key, QuotaSourceKey::Provider { .. });
        Self {
            key,
            card: None,
            with_plan: false,
            lang: None,
            official,
            failures_wait_max_age: false,
            source: None,
            cached_failures_stale: false,
        }
    }

    /// 这次是替一张卡查的，`source` 是它解析好的来源：查的是不是官方接口以它为准，取数时
    /// 也带着它。
    pub fn resolved(mut self, source: &QuotaSource) -> Self {
        self = self.official_api(source.queries_official_api());
        self.source = Some(source.clone());
        self
    }

    /// 替一张卡查时它解析好的来源。
    pub fn source(&self) -> Option<&QuotaSource> {
        self.source.as_ref()
    }

    /// 按供应商存的键查的是不是官方账号接口：来源解析的结果说了算
    /// （`QuotaSource::queries_official_api`）。账号、客户端登录的键恒为是，这里改不了。
    pub fn official_api(mut self, official: bool) -> Self {
        if matches!(self.key, QuotaSourceKey::Provider { .. }) {
            self.official = official;
        }
        self
    }

    /// 这次查的是不是官方账号的接口。
    pub fn queries_official_api(&self) -> bool {
        self.official
    }

    /// 没查到的结果也在 `max_age` 内复用：托盘面板替不在用的卡补查，不论成败都按这张卡
    /// 自己的间隔，一直失败的卡不会每次弹出面板都再查一遍。
    pub fn failures_wait_max_age(mut self) -> Self {
        self.failures_wait_max_age = true;
        self
    }

    /// 仓库里这个键下记着的失败这次不复用（成功的快照照常按 `max_age`）。
    pub(super) fn cached_failures_stale(mut self, stale: bool) -> Self {
        self.cached_failures_stale = stale;
        self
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

/// 一次刷新的结果。
#[derive(Debug, Clone)]
pub struct Refreshed {
    /// 取了数就是这次取到的那份（带失败类别；取数以确定性的报错告终时是仓库里那份失败
    /// 占位）；没取数就是仓库里现在该展示的那份，仓库里也没有时是一份对应形状的空结果。
    pub raw: QuotaRaw,
    /// 这次有没有真的去取数
    pub fetched: bool,
    /// 没取数、仓库里也没有这个键的快照（被「只手动查询额度」拦下、还没查过）：`raw` 是空结果
    pub absent: bool,
    /// 这次写了仓库里的哪些键
    pub written: Vec<QuotaSourceKey>,
    pub claude_plan: Option<AccountPlan>,
    pub(super) agy_live_account: Option<String>,
}

impl Refreshed {
    fn existing(store: &QuotaStore, key: &QuotaSourceKey) -> Self {
        // 条目在、但上一次成功已经过了展示窗口（或从没成功过）：给一份失败结果，界面才有
        // 失败提示和重试入口，不会整块消失
        let found = store.with_entry(key, |entry| match entry.shown() {
            Some(raw) => raw.clone(),
            None if classify(entry.raw()).is_some() => entry.raw().clone(),
            None => QuotaRaw::failure(
                key.shape(),
                entry.failure().unwrap_or(QuotaFailureKind::Transient),
                "",
            ),
        });
        let absent = found.is_none();
        Self {
            raw: found.unwrap_or_else(|| QuotaRaw::absent(key.shape())),
            fetched: false,
            absent,
            written: Vec::new(),
            claude_plan: None,
            agy_live_account: None,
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

pub(super) fn is_agy(key: &QuotaSourceKey) -> bool {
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

/// 这个来源最后一次查到的额度数据，不取数（不读钥匙串、不起客户端、不发请求）。
///
/// 读的是仓库。只有两种账号的额度另外落盘（Antigravity、WorkBuddy：只有当前登着的号能
/// 实时查，切走的号要一直显示切走前查到的）：仓库里没有这个键的数据时——重启后、或者
/// 条目里只是一次失败的占位——取账号表里存的那份；这个键在仓库里还没有条目的话顺手装
/// 回去，之后托盘、展示模型、诊断读到的都是它。别处不直接读账号表里的那份
/// （`tests::persisted_quota_is_loaded_only_into_the_store` 守着）。
pub async fn last_known(app: &tauri::AppHandle, key: &QuotaSourceKey) -> Option<QuotaRaw> {
    let state = app.try_state::<AppState>()?;
    last_known_with(&state.quota_store, key, || load_persisted(app, key)).await
}

/// [`last_known`] 的核心（不碰应用句柄，方便测试）：`load` 读落盘的那份（账号不在了就
/// 读不到）。
///
/// 读盘期间别人可能动了这个键，两头都要防：
/// - 实时查询刚把结果写进来（装不回去）：给仓库里现在那份，不拿盘上的旧值顶掉新的；
/// - 账号刚被删、快照刚清掉（`forget_account`）：装回去之后再读一次盘，账号已经不在
///   就把刚装的撤掉。删除是先删账号再清快照，所以要么这里看到账号没了，要么清快照
///   排在装回之后，两种顺序都不会留下已删账号的条目。
pub(crate) async fn last_known_with<F, Fut>(
    store: &QuotaStore,
    key: &QuotaSourceKey,
    load: F,
) -> Option<QuotaRaw>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Option<QuotaRaw>>,
{
    let held = || {
        store
            .with_entry(key, |entry| {
                entry.raw().success().then(|| entry.raw().clone())
            })
            .flatten()
    };
    if let Some(raw) = held() {
        return Some(raw);
    }
    let persisted = load().await?;
    if !store.restore(key.clone(), persisted.clone()) {
        // 条目里只是失败占位时仍给盘上的那份，占位不动
        return held().or(Some(persisted));
    }
    if load().await.is_none() {
        store.invalidate(key);
        return None;
    }
    Some(persisted)
}

/// 「只手动查询额度」拦不拦这次刷新：只拦自动触发的官方账号接口查询；第三方余额 / 套餐 /
/// 脚本不是官方账号，照常刷新。查的是不是官方接口由来源解析给出，不看键的种类——授权中心
/// 里定不出账号时回退到按供应商存的官方订阅、Copilot 查询同样要拦。
fn blocked_by_policy(request: &QuotaRequest, trigger: QuotaTrigger, manual_only: bool) -> bool {
    trigger == QuotaTrigger::Auto && manual_only && request.official
}

/// 仓库里的快照还够不够新。成功的结果在 `max_age` 内算新；没查到的结果最多复用
/// [`FAILURE_MAX_AGE`]（`failures_wait_max_age` 时和成功的一样按 `max_age`）。`max_age`
/// 为零时什么都不算新。新不新按最近一次尝试的时间算，不论那次成败。
///
/// 「这个号现在查不了」的结果从不算新：再问一次只是读它上次查到的（不起 agy、不连
/// WorkBuddy），而它一旦变成当前登录的号（切了号、客户端开起来了），下一次就该真的去查。
fn is_fresh(entry: &QuotaEntry, max_age: Duration, failures_wait_max_age: bool, now: i64) -> bool {
    let limit = match entry.failure() {
        None => max_age,
        Some(QuotaFailureKind::Unavailable) => Duration::ZERO,
        Some(_) if failures_wait_max_age => max_age,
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
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Option<Refreshed> {
    let key = &request.key;
    let fresh = || {
        store
            .with_entry(key, |entry| {
                !(request.cached_failures_stale && entry.failure().is_some())
                    && is_fresh(entry, max_age, request.failures_wait_max_age, now_millis())
            })
            .unwrap_or(false)
    };
    (blocked_by_policy(request, trigger, manual_only) || fresh())
        .then(|| Refreshed::existing(store, key))
}

/// 刷新入口的核心（不碰应用句柄，方便测试）：策略、时效、强制、取数、写仓库。
///
/// `gate` 是慢查询的串行锁：排到之后先再看一眼时效，前一个请求刚查完就直接用它的结果，
/// 不另查一次。取数报错时按报错带的类别在仓库里记一次失败：
/// - 瞬时（传输层失败）：已有数据不动，原样返回 `Err`——界面的查询以 reject 保留上次的结果；
/// - 其余类别是确定性的：覆盖旧数据，返回 `Ok`，结果就是仓库里那份带类别的失败占位，
///   和取到一份失败结果一样往下走（发事件、界面立刻收掉旧额度）。
pub(crate) async fn refresh_with<F, Fut>(
    store: &QuotaStore,
    manual_only: bool,
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
    gate: Option<&tokio::sync::Mutex<()>>,
    fetch: F,
) -> Result<Refreshed, QuotaFetchError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Fetched, QuotaFetchError>>,
{
    let key = &request.key;
    if let Some(existing) = reusable(store, manual_only, request, max_age, trigger) {
        return Ok(existing);
    }
    let _serial = match gate {
        Some(gate) => {
            let guard = gate.lock().await;
            if let Some(existing) = reusable(store, manual_only, request, max_age, trigger) {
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
                absent: false,
                written,
                claude_plan: fetched.claude_plan,
                agy_live_account: fetched.agy_live_account,
            })
        }
        Err(error) => {
            let entry = store.put_error(key.clone(), &error);
            if error.kind == QuotaFailureKind::Transient {
                return Err(error);
            }
            let raw = entry
                .map(|entry| entry.raw().clone())
                .unwrap_or_else(|| QuotaRaw::failure(key.shape(), error.kind, &error.message));
            Ok(Refreshed {
                raw,
                fetched: true,
                absent: false,
                written: vec![key.clone()],
                claude_plan: None,
                agy_live_account: None,
            })
        }
    }
}

fn shape_name(shape: QuotaShape) -> &'static str {
    match shape {
        QuotaShape::Subscription => "subscription",
        QuotaShape::Script => "script",
        QuotaShape::Copilot => "copilot",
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
/// - `trigger` 为自动、且开了「只手动查询额度」时，查官方账号接口的请求不取数，返回现有快照；
/// - 快照比 `max_age` 新就直接返回它；`max_age` 为零每次都查；
/// - 取了数：先写仓库，再发 `usage-cache-updated`，再合并刷新托盘。
///
/// `Err` 只有一种：取数以瞬时的报错告终（传输层失败：网络、超时）。仓库里记一次瞬时
/// 失败，不发事件——界面的查询以 reject 保留上次的结果，事件会把它盲写掉。其余类别的报错
/// 是确定性的，和失败结果一样以 `Ok` 返回（带类别的失败占位），照常写仓库、发事件。
pub async fn refresh(
    app: &tauri::AppHandle,
    request: impl Into<QuotaRequest>,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Result<Refreshed, String> {
    let request = normalized(request.into());
    let mut refreshed = refresh_request(app, &request, max_age, trigger).await?;
    if !refreshed.fetched {
        restamp_reused_workbuddy(app, &request.key, &mut refreshed.raw).await;
    }
    Ok(refreshed)
}

async fn refresh_request(
    app: &tauri::AppHandle,
    request: &QuotaRequest,
    max_age: Duration,
    trigger: QuotaTrigger,
) -> Result<Refreshed, QuotaFetchError> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| QuotaFetchError::config(missing_state("App")))?;
    let manual_only = crate::settings::get_settings().official_quota_manual_only;
    // 被策略拦下的先放行：下面几步要读 agy 的登录（钥匙串）
    if blocked_by_policy(request, trigger, manual_only) {
        log_decision(request, trigger, "blocked");
        return Ok(Refreshed::existing(&state.quota_store, &request.key));
    }
    // agy 的登录一次刷新只读一次钥匙串，清旧号的额度、排队、取数都用这一次读到的
    let agy_login = AgyLogin::read(app, &request.key).await;
    drop_agy_quota_of_previous_login(&state.quota_store, &request.key, &agy_login);
    // 没查到的记录只在还是同一份登录时复用：登录刚完成、换了号，下一次就真的去查
    let request = &scoped_to_agy_login(request, &AGY_LIVE_FAILURES, &agy_login, max_age);
    if let Some(existing) = reusable(&state.quota_store, manual_only, request, max_age, trigger) {
        log_decision(request, trigger, "reused");
        return Ok(existing);
    }
    let gate = serial_gate(app, &request.key, &agy_login).await;
    // 要起 agy 的查询：同一份登录刚超时 / 没查到时，另一个键（和排在锁后面的）用那次的结果
    let agy_live = gate.is_some() && is_agy(&request.key);
    let outcome = refresh_with(
        &state.quota_store,
        manual_only,
        request,
        max_age,
        trigger,
        gate,
        || async {
            if agy_live {
                let live = || fetch(app, request, &agy_login);
                fetch_agy_live(&AGY_LIVE_FAILURES, &agy_login, max_age, live).await
            } else {
                fetch(app, request, &agy_login).await
            }
        },
    )
    .await;
    match &outcome {
        Ok(refreshed) if refreshed.fetched => {
            match classify(&refreshed.raw) {
                None => log_decision(request, trigger, "fetched"),
                Some(kind) => log_decision(request, trigger, &format!("fetched {kind:?}")),
            }
            note_agy_client_login_owner(&refreshed.written, &refreshed.agy_live_account);
            for key in &refreshed.written {
                emit_updated(app, key, request.card.as_ref(), &refreshed.raw);
            }
            crate::tray::schedule_tray_refresh(app);
        }
        // 排队时前一个请求刚查完：用的是它的结果
        Ok(_) => log_decision(request, trigger, "reused"),
        Err(error) => {
            log_decision(request, trigger, &format!("err {:?}", error.kind));
            crate::tray::schedule_tray_refresh(app);
        }
    }
    outcome
}

/// 诊断日志里怎么称呼一个来源：只有键的种类和它属于哪个服务 / 应用，不带账号、供应商 id。
fn source_label(key: &QuotaSourceKey) -> String {
    match key {
        QuotaSourceKey::ClientLogin { app } => format!("clientLogin/{}", app.as_str()),
        QuotaSourceKey::Account { service, .. } => format!("account/{service:?}"),
        QuotaSourceKey::Provider { app, .. } => format!("provider/{}", app.as_str()),
    }
}

/// 刷新入口每次的决定记一条调试日志：谁发起的、查的是哪类来源、结果是被策略拦下、复用了
/// 快照、取了数（带失败类别）还是报错。不记账号 id、令牌和原始结果。
fn log_decision(request: &QuotaRequest, trigger: QuotaTrigger, outcome: &str) {
    log::debug!(
        "[Quota] {} official={} trigger={trigger:?} -> {outcome}",
        source_label(&request.key),
        request.official,
    );
}

/// 替一张卡刷新一次，再给它现在的展示模型（`get_quota_view` 命令用）。`read_only` 时不
/// 刷新，只读仓库里现有的快照。来源没有键（定不出账号）、仓库里还没有它的快照时为 `None`。
///
/// 刷新和读用的是同一个键：先按平台归一（不能切号的平台 Antigravity 账号的额度存在客户端
/// 登录的键下），再刷新、再读。
pub async fn refresh_view(
    app: &tauri::AppHandle,
    source: &QuotaSource,
    card: (AppType, String),
    trigger: QuotaTrigger,
    read_only: bool,
) -> Result<Option<QuotaPresentation>, String> {
    let Some(request) = source.request() else {
        return Ok(None);
    };
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| missing_state("App"))?;
    let request = request.for_card(card.0, card.1);
    refresh_view_with(&state.quota_store, request, read_only, |request| {
        refresh_interactive(app, request, trigger)
    })
    .await
}

/// [`refresh_view`] 的核心（不碰应用句柄，方便测试）：`refresh` 是这一次刷新。刷新报错
/// （只有瞬时的传输层失败）原样返回；别的结果都已经落在仓库里，读出来就是。
pub(crate) async fn refresh_view_with<F, Fut, E>(
    store: &QuotaStore,
    request: QuotaRequest,
    read_only: bool,
    refresh: F,
) -> Result<Option<QuotaPresentation>, E>
where
    F: FnOnce(QuotaRequest) -> Fut,
    Fut: Future<Output = Result<Refreshed, E>>,
{
    let request = normalized(request);
    let key = request.key.clone();
    if !read_only {
        refresh(request).await?;
    }
    Ok(view_for_key(store, &key))
}

/// 界面上的额度命令用的刷新：时效按键取（见 [`interactive_max_age`]）。
pub async fn refresh_interactive(
    app: &tauri::AppHandle,
    request: impl Into<QuotaRequest>,
    trigger: QuotaTrigger,
) -> Result<Refreshed, String> {
    let request = normalized(request.into());
    let max_age = interactive_max_age(&request.key, trigger);
    refresh(app, request, max_age, trigger).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::UsageResult;
    use crate::services::quota::copilot::CopilotQuota;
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

    fn copilot_account() -> QuotaSourceKey {
        QuotaSourceKey::account(QuotaAccountService::Copilot, "gh-1")
    }

    fn copilot(remaining: i64) -> CopilotQuota {
        CopilotQuota::fetched(crate::services::quota::copilot_usage_fixture(
            300, remaining,
        ))
    }

    fn credits_left(raw: &QuotaRaw) -> Option<i64> {
        let usage = raw.as_copilot()?.usage.as_ref()?;
        Some(usage.quota_snapshots.premium_interactions.remaining)
    }

    /// Copilot 账号的额度和别的官方账号一样受刷新入口约束：开了「只手动查询额度」时自动
    /// 触发的（卡片轮询、托盘悬停、托盘面板）不发请求，给现有快照或标明没查过；手动刷新
    /// 照常查。确定性的报错换成带类别的失败占位，瞬时的报错留着上一次查到的用量。
    #[tokio::test]
    async fn copilot_account_quota_follows_policy_and_failure_rules() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = copilot_account();
        assert!(QuotaRequest::new(key.clone()).queries_official_api());

        let blocked = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(copilot(180).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 0, "只手动：自动触发不发请求");
        assert!(blocked.absent && !blocked.fetched);
        assert_eq!(blocked.raw.shape(), QuotaShape::Copilot);
        assert!(!store.contains(&key));

        let manual = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(copilot(180).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 1, "手动刷新不受这个开关限制");
        assert_eq!(credits_left(&manual.raw), Some(180));
        assert_eq!(manual.written, vec![key.clone()]);

        let reused = fetcher
            .run(
                &store,
                true,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(copilot(10).into()),
            )
            .await
            .unwrap();
        assert_eq!(fetcher.calls(), 1);
        assert!(!reused.absent && !reused.fetched);
        assert_eq!(credits_left(&reused.raw), Some(180), "给的是现有快照");

        // 没开只手动：自动触发照常查。瞬时报错原样返回，用量留着
        let transient = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Err(QuotaFetchError::transient("timed out")),
            )
            .await;
        assert_eq!(fetcher.calls(), 2);
        assert_eq!(transient.unwrap_err().kind, QuotaFailureKind::Transient);
        let entry = store.get(&key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Transient));
        assert_eq!(entry.shown().and_then(credits_left), Some(180));

        // 确定性的报错：带类别的失败占位，旧用量不再留
        let expired = fetcher
            .run(
                &store,
                false,
                &key,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Err(QuotaFetchError::login_expired("token rejected")),
            )
            .await
            .unwrap();
        assert!(expired.fetched && !expired.raw.success());
        assert_eq!(classify(&expired.raw), Some(QuotaFailureKind::LoginExpired));
        assert_eq!(
            store.get(&key).unwrap().failure(),
            Some(QuotaFailureKind::LoginExpired)
        );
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
            result: Result<QuotaRaw, QuotaFetchError>,
        ) -> Result<Refreshed, QuotaFetchError> {
            self.request(
                store,
                manual_only,
                &QuotaRequest::new(key.clone()),
                max_age,
                trigger,
                result,
            )
            .await
        }

        async fn request(
            &self,
            store: &QuotaStore,
            manual_only: bool,
            request: &QuotaRequest,
            max_age: Duration,
            trigger: QuotaTrigger,
            result: Result<QuotaRaw, QuotaFetchError>,
        ) -> Result<Refreshed, QuotaFetchError> {
            refresh_with(
                store,
                manual_only,
                request,
                max_age,
                trigger,
                None,
                || async {
                    self.calls.fetch_add(1, Ordering::SeqCst);
                    result.map(Fetched::from)
                },
            )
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
        assert!(!empty.fetched && empty.absent && empty.written.is_empty());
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
        assert!(!cached.fetched && !cached.absent);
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
        assert!(is_fresh(&ok, five_minutes, false, 299_999));
        assert!(!is_fresh(&ok, five_minutes, false, 300_000));
        assert!(
            !is_fresh(&ok, Duration::ZERO, false, 0),
            "时效为零什么都不算新"
        );

        for kind in [
            QuotaFailureKind::LoginExpired,
            QuotaFailureKind::NoCredentials,
            QuotaFailureKind::ConfigError,
            QuotaFailureKind::Transient,
        ] {
            let failed = entry_at(failed(kind), 0);
            assert!(is_fresh(&failed, five_minutes, false, 19_999), "{kind:?}");
            assert!(!is_fresh(&failed, five_minutes, false, 20_000), "{kind:?}");
            assert!(
                !is_fresh(&failed, Duration::from_secs(10), false, 10_000),
                "{kind:?}：时效比 20 秒短时按时效"
            );
            // 托盘面板补查：失败的结果也按这张卡自己的间隔
            assert!(is_fresh(&failed, five_minutes, true, 299_999), "{kind:?}");
            assert!(!is_fresh(&failed, five_minutes, true, 300_000), "{kind:?}");
        }
    }

    /// 托盘面板替不在用的卡补查：一直失败的卡在它自己的间隔内不再查（看的是最近一次尝试
    /// 的时间，不论成败）；过了间隔再查。别的触发方仍然 20 秒后就重试。
    #[tokio::test]
    async fn panel_refresh_throttles_a_failing_card_by_its_own_interval() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = third_party();
        let interval = 5 * MINUTE;
        let panel = QuotaRequest::new(key.clone()).failures_wait_max_age();
        let now = now_millis();

        for (name, failure) in [
            ("确定性失败的结果", None),
            ("传输报错", Some(QuotaFetchError::transient("timed out"))),
        ] {
            store.invalidate(&key);
            match &failure {
                None => store.put_at(key.clone(), script(false).into(), now - 60_000),
                Some(error) => store.put_error_at(key.clone(), error, now - 60_000),
            };
            let before = fetcher.calls();
            let reused = fetcher
                .request(
                    &store,
                    false,
                    &panel,
                    interval,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(!reused.fetched, "{name}：间隔内不再查");
            assert_eq!(fetcher.calls(), before, "{name}");

            // 同一份失败，卡片自己的自动查询 20 秒后就重试
            let retried = fetcher
                .run(
                    &store,
                    false,
                    &key,
                    interval,
                    QuotaTrigger::Auto,
                    Ok(script(false).into()),
                )
                .await
                .unwrap();
            assert!(retried.fetched, "{name}");
        }

        // 过了间隔：面板也重查
        store.put_at(
            key.clone(),
            script(false).into(),
            now - interval.as_millis() as i64 - 1,
        );
        let due = fetcher
            .request(
                &store,
                false,
                &panel,
                interval,
                QuotaTrigger::Auto,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(due.fetched);
    }

    /// 「只手动查询额度」看的是这次查询打不打官方账号接口，不是键的种类：授权中心里定不出
    /// 账号、回退到按供应商存的官方订阅 / Copilot 查询同样不自动查；手动刷新照查。
    #[tokio::test]
    async fn manual_only_blocks_official_queries_stored_under_a_provider_key() {
        let key = third_party();
        let official = QuotaRequest::new(key.clone()).official_api(true);
        let script_only = QuotaRequest::new(key.clone()).official_api(false);
        assert!(blocked_by_policy(&official, QuotaTrigger::Auto, true));
        assert!(!blocked_by_policy(&official, QuotaTrigger::Manual, true));
        assert!(!blocked_by_policy(&official, QuotaTrigger::Auto, false));
        assert!(!blocked_by_policy(&script_only, QuotaTrigger::Auto, true));
        // 账号、客户端登录的键恒为官方接口，改不成不是
        for key in [official_key_of_client(), self::official()] {
            let request = QuotaRequest::new(key).official_api(false);
            assert!(blocked_by_policy(&request, QuotaTrigger::Auto, true));
        }

        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let blocked = fetcher
            .request(
                &store,
                true,
                &official,
                Duration::ZERO,
                QuotaTrigger::Auto,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(!blocked.fetched && blocked.written.is_empty());
        assert_eq!(fetcher.calls(), 0);
        assert!(!store.contains(&key));

        let manual = fetcher
            .request(
                &store,
                true,
                &official,
                Duration::ZERO,
                QuotaTrigger::Manual,
                Ok(script(true).into()),
            )
            .await
            .unwrap();
        assert!(manual.fetched);
        assert_eq!(fetcher.calls(), 1);
    }

    fn official_key_of_client() -> QuotaSourceKey {
        QuotaSourceKey::client_login(AppType::Claude)
    }

    /// 取数以报错告终：按报错带的类别记。只有传输层失败是瞬时——旧数据留着，报错原样
    /// 往上传（界面以 reject 保留上次的结果）。没有账号、登录过期、配置错误是确定性的：
    /// 覆盖旧数据，以 `Ok` 返回仓库里那份带类别的失败占位（界面和托盘一起收掉旧额度）。
    #[tokio::test]
    async fn fetch_errors_are_recorded_under_their_own_kind() {
        use QuotaFailureKind::*;
        let cases: Vec<(&str, QuotaFetchError, QuotaFailureKind)> = vec![
            (
                "网络错误",
                QuotaFetchError::transient("Network error: timed out"),
                Transient,
            ),
            (
                "授权中心里没有这个号",
                QuotaFetchError::no_credentials("account not found"),
                NoCredentials,
            ),
            (
                "上游 401",
                QuotaFetchError::login_expired("HTTP 401"),
                LoginExpired,
            ),
            (
                "供应商不存在",
                QuotaFetchError::config("provider not found"),
                ConfigError,
            ),
            (
                "程序内部的问题",
                QuotaFetchError::config("Codex OAuth state is unavailable"),
                ConfigError,
            ),
        ];
        let workbuddy = QuotaSourceKey::account(QuotaAccountService::Workbuddy, "wb");
        let codebuddy = QuotaSourceKey::account(QuotaAccountService::Codebuddy, "cb");
        for key in [third_party(), official(), workbuddy, codebuddy] {
            for (name, error, kind) in &cases {
                let store = QuotaStore::new();
                let fetcher = Fetcher::new();
                if let Some(good) = good_of(key.shape()) {
                    store.put(key.clone(), good);
                }

                let outcome = fetcher
                    .run(
                        &store,
                        false,
                        &key,
                        Duration::ZERO,
                        QuotaTrigger::Manual,
                        Err(error.clone()),
                    )
                    .await;
                let entry = store.get(&key).unwrap();
                assert_eq!(entry.failure(), Some(*kind), "{name}");

                if *kind == Transient {
                    assert_eq!(&outcome.unwrap_err(), error, "{name}：报错原样往上传");
                    if good_of(key.shape()).is_some() {
                        assert!(entry.raw().success(), "{name}：旧数据留着");
                    }
                    continue;
                }
                let refreshed =
                    outcome.unwrap_or_else(|e| panic!("{name}：确定性失败不走 Err: {e}"));
                assert!(refreshed.fetched && !refreshed.absent, "{name}");
                assert_eq!(refreshed.written, vec![key.clone()], "{name}：照常发事件");
                assert!(!refreshed.raw.success(), "{name}");
                assert_eq!(refreshed.raw.shape(), key.shape(), "{name}");
                assert!(
                    refreshed.raw.to_json().to_string().contains(&error.message),
                    "{name}：报错文案在结果里"
                );
                assert!(!entry.raw().success(), "{name}：旧数据被覆盖");
                // WorkBuddy 的结果只分「没登录」和「没查成」，类别记在条目上
                if key.shape() != QuotaShape::Workbuddy {
                    assert_eq!(classify(&refreshed.raw), Some(*kind), "{name}");
                    assert_eq!(classify(entry.raw()), Some(*kind), "{name}");
                }
            }
        }
    }

    /// 这种形状的一份成功结果（WorkBuddy、CodeBuddy 的测试里不造）。
    fn good_of(shape: QuotaShape) -> Option<QuotaRaw> {
        match shape {
            QuotaShape::Script => Some(script(true).into()),
            QuotaShape::Subscription => Some(good("cached").into()),
            QuotaShape::Copilot => Some(copilot(180).into()),
            QuotaShape::Codebuddy | QuotaShape::Workbuddy => None,
        }
    }

    /// 没取数（被策略拦下、复用）时给出的结果：仓库里没有这个键是空结果并标明 `absent`；
    /// 条目在、但上一次成功已经过了展示窗口（或从没成功过）时是一份失败结果，不是空结果
    /// ——不然卡片的额度区整块消失、没有失败提示。
    #[test]
    fn existing_snapshot_is_a_failure_once_the_last_good_data_has_expired() {
        let now = now_millis();
        for key in [third_party(), official(), copilot_account()] {
            let good = good_of(key.shape()).unwrap();
            let store = QuotaStore::new();

            let nothing = Refreshed::existing(&store, &key);
            assert!(nothing.absent && !nothing.fetched);
            assert!(!nothing.raw.success());

            // 刚成功过，又瞬时失败：窗口内照常给上一次成功的
            store.put_at(key.clone(), good.clone(), now - 60_000);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), now);
            let kept = Refreshed::existing(&store, &key);
            assert!(!kept.absent);
            assert!(kept.raw.success(), "{key:?}");

            // 上一次成功已经过了展示窗口
            store.invalidate(&key);
            store.put_at(key.clone(), good, now - KEEP_LAST_GOOD_MS - 1);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("timed out"), now);
            assert!(store
                .with_entry(&key, |entry| entry.shown().is_none())
                .unwrap());
            let expired = Refreshed::existing(&store, &key);
            assert!(!expired.absent, "条目还在：不是「没查过」");
            assert!(!expired.raw.success(), "{key:?}");
            assert_eq!(expired.raw.shape(), key.shape());
            assert_eq!(classify(&expired.raw), Some(QuotaFailureKind::Transient));

            // 从没成功过，一上来就连不上：给那次失败本身（带着报错文案）
            store.invalidate(&key);
            store.put_error_at(key.clone(), &QuotaFetchError::transient("dns failure"), now);
            let never = Refreshed::existing(&store, &key);
            assert!(!never.absent && !never.raw.success());
            assert_eq!(classify(&never.raw), Some(QuotaFailureKind::Transient));
            assert!(never.raw.to_json().to_string().contains("dns failure"));
        }
    }

    /// 只手动查询额度：展示为脚本、但脚本查询路径打的是官方账号接口的卡（第三方卡上存着
    /// 开着的官方订阅模板），主窗口的自动轮询不发请求——没有快照时标明「没查过」，
    /// 有快照时照常给；用户点刷新照查。普通第三方脚本卡照常自动查。
    #[tokio::test]
    async fn manual_only_stops_auto_polling_of_script_cards_that_query_official_apis() {
        use crate::provider::Provider;
        use crate::services::quota::{resolve, QuotaDisplay, QuotaRuntime};
        use serde_json::json;

        let card = |template: &str| -> Provider {
            serde_json::from_value(json!({
                "id": "relay",
                "name": "Relay",
                "category": "third_party",
                "settingsConfig": {
                    "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" },
                },
                "meta": { "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": template,
                } },
            }))
            .expect("provider fixture")
        };
        let request_of = |template: &str| {
            let source = resolve(&AppType::Claude, &card(template), &QuotaRuntime::default())
                .expect("card queries its usage");
            assert!(
                matches!(source.display, QuotaDisplay::Script { .. }),
                "{template}：界面按脚本额度画"
            );
            let request = source.request().expect("stored by provider");
            assert_eq!(request.key, third_party());
            (request, source.queries_official_api())
        };

        {
            let template = "official_subscription";
            let (request, official_api) = request_of(template);
            assert!(official_api, "{template}");
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let poll = |trigger| {
                fetcher.request(
                    &store,
                    true,
                    &request,
                    Duration::ZERO,
                    trigger,
                    Ok(script(true).into()),
                )
            };

            let idle = poll(QuotaTrigger::Auto).await.unwrap();
            assert!(!idle.fetched && idle.absent, "{template}：没查过");
            assert_eq!(fetcher.calls(), 0, "{template}：自动轮询不发官方请求");

            let manual = poll(QuotaTrigger::Manual).await.unwrap();
            assert!(manual.fetched && manual.raw.success(), "{template}");
            assert_eq!(fetcher.calls(), 1);

            let shown = poll(QuotaTrigger::Auto).await.unwrap();
            assert!(!shown.fetched && !shown.absent, "{template}");
            assert!(shown.raw.success(), "{template}：已有结果照常显示");
            assert_eq!(fetcher.calls(), 1);

            // 没开「只手动查询」：照常自动查
            let fetched = fetcher
                .request(
                    &store,
                    false,
                    &request,
                    Duration::ZERO,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(fetched.fetched);
        }

        // 第三方余额 / 自定义脚本不是官方账号：只手动查询不拦它
        for template in ["balance", "custom"] {
            let (request, official_api) = request_of(template);
            assert!(!official_api, "{template}");
            let store = QuotaStore::new();
            let fetcher = Fetcher::new();
            let polled = fetcher
                .request(
                    &store,
                    true,
                    &request,
                    Duration::ZERO,
                    QuotaTrigger::Auto,
                    Ok(script(true).into()),
                )
                .await
                .unwrap();
            assert!(polled.fetched && !polled.absent, "{template}");
            assert_eq!(fetcher.calls(), 1, "{template}");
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
            false,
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
                Err(QuotaFetchError::transient("Network error: timed out")),
            )
            .await
            .unwrap_err();
        assert_eq!(
            error,
            QuotaFetchError::transient("Network error: timed out")
        );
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

    /// 同一份结果属于几个键（agy 当前登录）：查到了都写；没查到只记在被查的那个键上——
    /// 仓库不替没被问到的键记失败（它下面可能还留着可信的数据）。另一个键在失败复用窗口
    /// 里被问到时不会再起一次 agy：那由 `fetch::AgyLiveFailures` 按登录共用，见
    /// `fetch::tests::keys_of_the_same_login_share_one_failed_live_query`。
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
            &QuotaRequest::new(requested.clone()),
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
            &QuotaRequest::new(requested.clone()),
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
        let request = QuotaRequest::new(key.clone());
        let query = || {
            refresh_with(
                &store,
                false,
                &request,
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
            &request,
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

    fn agy_quota(utilization: f64) -> SubscriptionQuota {
        let mut quota = good("agy");
        quota.tiers = vec![crate::services::subscription::QuotaTier {
            name: "agy_gemini_five_hour".to_string(),
            utilization,
            resets_at: None,
            used_value_usd: None,
            max_value_usd: None,
        }];
        quota
    }

    fn utilization_of(raw: &QuotaRaw) -> Option<f64> {
        Some(raw.as_subscription()?.tiers.first()?.utilization)
    }

    /// Antigravity 的 `/usage` 超时（取数报错、没有结果）和别的失败一样只挡 20 秒：这段
    /// 时间里排队的、托盘悬停的请求不再起 agy；过了 20 秒就重查，托盘的 5 分钟窗口也不例外。
    /// 查到之后在窗口内复用。（上游 #10232 的 `LAST_LIVE_QUERY` 缓存在这里由仓库承担。）
    #[tokio::test]
    async fn agy_timeouts_are_reused_for_twenty_seconds_even_within_the_tray_window() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let tray = tray_max_age(&key);
        assert_eq!(tray, Duration::from_secs(300));
        let timeout = "Antigravity quota query timed out";
        let auto = |result| fetcher.run(&store, false, &key, tray, QuotaTrigger::Auto, result);

        // 1. 超时在 20 秒内复用：不再起 agy，给出的还是那次超时
        let first = auto(Err(QuotaFetchError::transient(timeout))).await;
        assert_eq!(first.unwrap_err().message, timeout);
        assert_eq!(fetcher.calls(), 1);

        let cached_fail = auto(Ok(agy_quota(50.0).into())).await.unwrap();
        assert!(!cached_fail.fetched && !cached_fail.raw.success());
        assert_eq!(
            classify(&cached_fail.raw),
            Some(QuotaFailureKind::Transient)
        );
        assert_eq!(
            cached_fail.raw.as_subscription().unwrap().error.as_deref(),
            Some(timeout)
        );
        assert_eq!(fetcher.calls(), 1);

        // 2. 过了 20 秒失败过期（托盘窗口是 300 秒也一样），重新查
        store.put_error_at(
            key.clone(),
            &QuotaFetchError::transient(timeout),
            now_millis() - 25_000,
        );
        let retried_fail = auto(Ok(SubscriptionQuota::error(
            "agy",
            CredentialStatus::Valid,
            "failed".into(),
        )
        .into()))
        .await
        .unwrap();
        assert!(retried_fail.fetched && !retried_fail.raw.success());
        assert_eq!(fetcher.calls(), 2);

        // 3. 查成功的写进仓库，25 秒后仍在 300 秒的复用窗口内
        store.put_at(
            key.clone(),
            SubscriptionQuota::error("agy", CredentialStatus::Valid, "failed".into()).into(),
            now_millis() - 25_000,
        );
        let ok = auto(Ok(agy_quota(35.0).into())).await.unwrap();
        assert!(ok.fetched && ok.raw.success());
        assert_eq!(fetcher.calls(), 3);

        store.put_at(key.clone(), agy_quota(35.0).into(), now_millis() - 25_000);
        let cached = auto(Ok(agy_quota(99.0).into())).await.unwrap();
        assert!(!cached.fetched);
        assert_eq!(utilization_of(&cached.raw), Some(35.0));
        assert_eq!(fetcher.calls(), 3);
    }

    /// 手动刷新（上游 #10101 的 `force`）跳过仓库里刚记下的失败和成功，自动触发照常复用。
    #[tokio::test]
    async fn agy_manual_refresh_bypasses_cached_failure_and_success_while_auto_reuses() {
        let store = QuotaStore::new();
        let fetcher = Fetcher::new();
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let tray = tray_max_age(&key);
        let run = |trigger, result| {
            let max_age = match trigger {
                QuotaTrigger::Manual => interactive_max_age(&key, trigger),
                QuotaTrigger::Auto => tray,
            };
            fetcher.run(&store, false, &key, max_age, trigger, result)
        };

        // 1. 记下一次失败
        let fail = run(
            QuotaTrigger::Auto,
            Ok(SubscriptionQuota::not_found("agy").into()),
        )
        .await
        .unwrap();
        assert!(!fail.raw.success());
        assert_eq!(fetcher.calls(), 1);

        // 自动触发在 20 秒内仍复用失败
        let reused_fail = run(QuotaTrigger::Auto, Ok(agy_quota(10.0).into()))
            .await
            .unwrap();
        assert!(!reused_fail.raw.success());
        assert_eq!(fetcher.calls(), 1);

        // 手动刷新跳过失败，并把最新的成功结果写回仓库
        let forced_ok = run(QuotaTrigger::Manual, Ok(agy_quota(20.0).into()))
            .await
            .unwrap();
        assert!(forced_ok.fetched && forced_ok.raw.success());
        assert_eq!(utilization_of(&forced_ok.raw), Some(20.0));
        assert_eq!(forced_ok.written, vec![key.clone()]);
        assert_eq!(fetcher.calls(), 2);

        // 自动触发复用刚写回的成功结果
        let reused_ok = run(QuotaTrigger::Auto, Ok(agy_quota(80.0).into()))
            .await
            .unwrap();
        assert_eq!(utilization_of(&reused_ok.raw), Some(20.0));
        assert!(!reused_ok.fetched && reused_ok.written.is_empty());
        assert_eq!(fetcher.calls(), 2);

        // 手动刷新同样跳过成功的结果
        let forced_refresh = run(QuotaTrigger::Manual, Ok(agy_quota(45.0).into()))
            .await
            .unwrap();
        assert_eq!(utilization_of(&forced_refresh.raw), Some(45.0));
        assert!(forced_refresh.fetched);
        assert_eq!(fetcher.calls(), 3);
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

    /// 落盘的上一次结果只经这里回到仓库：仓库里有这个键的数据就用它（不读盘）；没有条目
    /// 时读盘并装回去，装回来的带着「现在查不了」，从不算新，下一次刷新照常去查；条目里
    /// 只是失败占位时给落盘的那份，占位留着（「刚查过、没查到」的记录不丢）。
    #[tokio::test]
    async fn last_known_reads_the_store_and_restores_the_persisted_copy_once() {
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let loads = AtomicUsize::new(0);
        let load = |persisted: Option<SubscriptionQuota>| {
            let loads = &loads;
            move || {
                let persisted = persisted.clone();
                async move {
                    loads.fetch_add(1, Ordering::SeqCst);
                    persisted.map(|quota| QuotaRaw::from(quota.unavailable()))
                }
            }
        };
        let plan = |raw: Option<QuotaRaw>| {
            raw.as_ref()
                .and_then(|raw| plan_of(raw).map(str::to_string))
        };

        // 没有条目、盘上也没有
        let store = QuotaStore::new();
        assert!(last_known_with(&store, &key, load(None)).await.is_none());
        assert!(!store.contains(&key));

        // 没有条目、盘上有：装回仓库
        let restored = last_known_with(&store, &key, load(Some(good("saved")))).await;
        assert_eq!(plan(restored).as_deref(), Some("saved"));
        let entry = read(&store, &key).expect("restored into the store");
        assert_eq!(plan_of(entry.raw()), Some("saved"));
        assert_eq!(entry.failure(), Some(QuotaFailureKind::Unavailable));
        assert_eq!(entry.last_success_at(), None, "不算这个进程里的一次成功");
        assert!(entry.shown().is_some(), "照常展示");
        assert!(
            !is_fresh(&entry, MINUTE, true, entry.last_attempt_at()),
            "装回来的从不算新：下一次刷新照常去查"
        );

        // 仓库里已经有数据：不再读盘
        let before = loads.load(Ordering::SeqCst);
        let held = last_known_with(&store, &key, load(Some(good("newer on disk")))).await;
        assert_eq!(plan(held).as_deref(), Some("saved"));
        assert_eq!(loads.load(Ordering::SeqCst), before);

        // 实时查到的覆盖装回来的；之后读到的是实时那份
        store.put(key.clone(), good("live"));
        let live = last_known_with(&store, &key, load(Some(good("saved")))).await;
        assert_eq!(plan(live).as_deref(), Some("live"));

        // 条目里只是失败占位：给盘上的那份，占位不动
        let store = QuotaStore::new();
        store.put_error(key.clone(), &QuotaFetchError::config("agy not installed"));
        let attempted = read(&store, &key).unwrap().last_attempt_at();
        let fallback = last_known_with(&store, &key, load(Some(good("saved")))).await;
        assert_eq!(plan(fallback).as_deref(), Some("saved"));
        let entry = read(&store, &key).unwrap();
        assert_eq!(entry.failure(), Some(QuotaFailureKind::ConfigError));
        assert!(!entry.raw().success());
        assert_eq!(entry.last_attempt_at(), attempted);
    }

    /// 读盘期间实时查询把结果写进了这个键：给仓库里现在那份。拿盘上的旧值回去，取数函数
    /// 会把它当成「这个号上一次的额度」再写回来，盖掉刚查到的。
    #[tokio::test]
    async fn last_known_prefers_a_live_result_written_while_loading_from_disk() {
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let store = QuotaStore::new();
        let raced = last_known_with(&store, &key, || async {
            // 读盘的这一会儿，另一次刷新查到了新的
            store.put(key.clone(), good("live"));
            Some(QuotaRaw::from(good("stale on disk").unavailable()))
        })
        .await;
        assert_eq!(raced.as_ref().and_then(plan_of), Some("live"));
        let entry = read(&store, &key).unwrap();
        assert_eq!(plan_of(entry.raw()), Some("live"));
        assert_eq!(entry.failure(), None, "实时那份原样留着");
    }

    /// 读盘之后、装回之前账号被删了（`forget_account` 已经清过快照）：装回去的那份撤掉，
    /// 仓库里不留已删账号的条目。
    #[tokio::test]
    async fn last_known_does_not_bring_back_an_account_deleted_meanwhile() {
        let key = QuotaSourceKey::account(QuotaAccountService::Agy, "alice");
        let store = QuotaStore::new();
        let reads = AtomicUsize::new(0);
        let gone = last_known_with(&store, &key, || async {
            // 第一次读到；再读时账号已经不在账号表里
            (reads.fetch_add(1, Ordering::SeqCst) == 0)
                .then(|| QuotaRaw::from(good("saved").unavailable()))
        })
        .await;
        assert!(gone.is_none());
        assert!(!store.contains(&key));
        assert_eq!(reads.load(Ordering::SeqCst), 2);

        // 别的键下的快照不受牵连
        let other = QuotaSourceKey::account(QuotaAccountService::Agy, "bob");
        store.put(other.clone(), good("bob"));
        let reads = AtomicUsize::new(0);
        last_known_with(&store, &key, || async {
            (reads.fetch_add(1, Ordering::SeqCst) == 0)
                .then(|| QuotaRaw::from(good("saved").unavailable()))
        })
        .await;
        assert!(store.contains(&other));
    }

    /// `get_quota_view` 的核心：替一张卡刷新一次再读展示模型，和别的额度命令守同样的规矩。
    /// - 自动触发、开了「只手动查询额度」：官方来源不取数，给仓库里现有的（没有就是空）；
    ///   第三方脚本照查；手动照查；
    /// - 确定性失败以 `Ok` 返回，展示模型是失败 / 不显示；
    /// - 瞬时的传输层失败是 `Err`，仓库里上一次的结果不动，只读再读一次就是它；
    /// - 只读时不取数。
    #[tokio::test]
    async fn refresh_view_follows_the_refresh_policies_and_reads_the_refreshed_key() {
        use crate::services::subscription::QuotaTier;
        let tiers = |used: f64| {
            let mut quota = good("pro");
            quota.tiers = vec![QuotaTier {
                name: crate::services::subscription::TIER_FIVE_HOUR.to_string(),
                utilization: used,
                resets_at: None,
                used_value_usd: None,
                max_value_usd: None,
            }];
            quota
        };
        let fetches = AtomicUsize::new(0);
        // 一次刷新：`outcome` 是取数函数这次的结果
        let view = |store: &'static QuotaStore,
                    key: QuotaSourceKey,
                    manual_only: bool,
                    trigger: QuotaTrigger,
                    read_only: bool,
                    outcome: Result<QuotaRaw, QuotaFetchError>| {
            let fetches = &fetches;
            async move {
                refresh_view_with(
                    store,
                    QuotaRequest::new(key),
                    read_only,
                    |request| async move {
                        let max_age = interactive_max_age(&request.key, trigger);
                        refresh_with(
                            store,
                            manual_only,
                            &request,
                            max_age,
                            trigger,
                            None,
                            || async move {
                                fetches.fetch_add(1, Ordering::SeqCst);
                                outcome.map(Fetched::from)
                            },
                        )
                        .await
                    },
                )
                .await
            }
        };
        let fresh = || -> &'static QuotaStore { Box::leak(Box::new(QuotaStore::new())) };
        let left = |view: &QuotaPresentation| view.lines[0].left_rank();
        use crate::services::quota::QuotaViewStatus::{Failed, Hidden, Lines};

        // 「只手动查询额度」：自动触发的官方来源不取数
        let store = fresh();
        let blocked = view(
            store,
            official(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(tiers(10.0).into()),
        )
        .await
        .unwrap();
        assert!(blocked.is_none(), "没查过：没有展示模型");
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
        // 手动照查
        let manual = view(
            store,
            official(),
            true,
            QuotaTrigger::Manual,
            false,
            Ok(tiers(10.0).into()),
        )
        .await
        .unwrap()
        .expect("fetched");
        assert_eq!((manual.status, left(&manual)), (Lines, 90.0));
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        // 之后自动触发仍不取数，给现有的
        let kept = view(
            store,
            official(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(tiers(50.0).into()),
        )
        .await
        .unwrap()
        .expect("existing snapshot");
        assert_eq!(left(&kept), 90.0);
        assert_eq!(fetches.load(Ordering::SeqCst), 1);
        // 第三方脚本不受这个开关约束
        let script_ok = UsageResult {
            failure_kind: None,
            success: true,
            data: Some(vec![crate::provider::UsageData {
                plan_name: None,
                extra: None,
                is_valid: Some(true),
                invalid_message: None,
                total: None,
                used: None,
                remaining: Some(5.0),
                unit: None,
            }]),
            error: None,
        };
        let relay = view(
            store,
            third_party(),
            true,
            QuotaTrigger::Auto,
            false,
            Ok(script_ok.into()),
        )
        .await
        .unwrap()
        .expect("script fetched");
        assert_eq!(relay.status, Lines);
        assert_eq!(fetches.load(Ordering::SeqCst), 2);

        // 确定性失败：Ok，展示模型按失败 / 不显示
        let store = fresh();
        for (error, status, kind) in [
            (
                QuotaFetchError::login_expired("rejected"),
                Failed,
                QuotaFailureKind::LoginExpired,
            ),
            (
                QuotaFetchError::config("HTTP 403"),
                Failed,
                QuotaFailureKind::ConfigError,
            ),
            (
                QuotaFetchError::no_credentials("no account"),
                Hidden,
                QuotaFailureKind::NoCredentials,
            ),
        ] {
            let message = error.message.clone();
            let failed = view(
                store,
                official(),
                false,
                QuotaTrigger::Manual,
                false,
                Err(error),
            )
            .await
            .expect("deterministic failures are Ok")
            .expect("failure placeholder");
            assert_eq!(failed.status, status, "{kind:?}");
            let failure = failed.failure.expect("failure");
            assert_eq!(failure.kind, kind);
            assert_eq!(failure.message.as_deref(), Some(message.as_str()));
        }
        let failed_result = view(
            store,
            official(),
            false,
            QuotaTrigger::Manual,
            false,
            Ok(failed(QuotaFailureKind::ConfigError).into()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(failed_result.status, Failed);

        // 瞬时的传输层失败：Err；上一次的结果不动，只读读到的是它（标成上一次的）
        let store = fresh();
        let query = |outcome, read_only| {
            view(
                store,
                official(),
                false,
                QuotaTrigger::Manual,
                read_only,
                outcome,
            )
        };
        query(Ok(tiers(25.0).into()), false).await.unwrap();
        let before = fetches.load(Ordering::SeqCst);
        let error = query(Err(QuotaFetchError::transient("timed out")), false)
            .await
            .expect_err("transient errors are Err");
        assert_eq!(error.kind, QuotaFailureKind::Transient);
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1);
        let read = query(Ok(tiers(99.0).into()), true)
            .await
            .unwrap()
            .expect("last good snapshot");
        assert_eq!((read.status, left(&read), read.stale), (Lines, 75.0, true));
        assert_eq!(fetches.load(Ordering::SeqCst), before + 1, "只读不取数");
        // 从没查过的键只读：没有展示模型
        assert!(view(
            store,
            third_party(),
            false,
            QuotaTrigger::Manual,
            true,
            Ok(tiers(1.0).into())
        )
        .await
        .unwrap()
        .is_none());
    }

    #[test]
    fn trigger_is_read_from_the_command_argument() {
        let parse = |text: &str| serde_json::from_str::<QuotaTrigger>(text).ok();
        assert_eq!(parse("\"auto\""), Some(QuotaTrigger::Auto));
        assert_eq!(parse("\"manual\""), Some(QuotaTrigger::Manual));
        assert_eq!(parse("\"force\""), None);
    }
}
