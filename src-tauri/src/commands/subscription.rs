use std::str::FromStr;
use tauri::State;

use crate::app_config::AppType;
use crate::services::quota::{
    self, QuotaEntrySummary, QuotaPresentation, QuotaRequest, QuotaRuntime, QuotaSourceKey,
    QuotaSourceSummary, QuotaTrigger,
};
use crate::services::subscription::SubscriptionQuota;
use crate::settings::VisibleApps;
use crate::store::AppState;

/// 查询官方订阅额度
///
/// 读取 CLI 工具已有的 OAuth 凭据并调用官方 API 获取使用额度，经统一刷新入口取数：结果先
/// 写额度仓库，再 emit `usage-cache-updated`（前端 React Query 与托盘共享同一份最新数据），
/// 再通知托盘刷新。`trigger` 为 `auto` 是界面自己发起的（挂载、定时），开了「只手动查询
/// 额度」时不取数、返回现有快照；`manual` 是用户点的刷新。
/// - `Ok`（成功或失败）带着失败类别返回；确定性失败（含取数以确定性的报错告终：没有
///   账号、登录过期、配置错误）覆盖仓库里的旧额度，托盘据此收掉数字。瞬时失败的结果
///   （上游 5xx / 429）仓库里留着上一次成功的结果。
/// - `Err` 只有瞬时的传输层失败：在仓库里记一次瞬时失败、不 emit——前端 react-query
///   reject 保留上次 data（emit 失败快照会经 `useUsageCacheBridge` 盲写回 query 缓存，
///   抹掉旧值）。
#[tauri::command]
pub async fn get_subscription_quota(
    app: tauri::AppHandle,
    tool: String,
    trigger: QuotaTrigger,
) -> Result<SubscriptionQuota, String> {
    let Ok(app_type) = AppType::from_str(&tool) else {
        return crate::services::subscription::get_subscription_quota(&tool)
            .await
            .map_err(String::from);
    };
    let request = QuotaRequest::new(QuotaSourceKey::client_login(app_type)).with_plan();
    let refreshed = quota::refresh_interactive(&app, request, trigger).await?;
    Ok(refreshed
        .raw
        .into_subscription()
        .unwrap_or_else(|| SubscriptionQuota::not_found(&tool)))
}

/// 一张卡的额度展示模型，连同它解析到的来源。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaCardView {
    /// 这张卡的额度来源（键、展示种类、查的是不是官方接口）
    pub source: QuotaSourceSummary,
    /// 现在画成什么；仓库里还没有这张卡的快照（没查过、定不出账号）时为 `null`
    pub view: Option<QuotaPresentation>,
}

/// 一张供应商卡的额度展示模型（与语言无关，见 `quota::QuotaPresentation`）：每一行是什么、
/// 数值、重置时间、是不是快用完，加上套餐名、失败类别、查询时间。托盘之外的展示面（小组件、
/// 状态栏、命令行…）用它画额度，不用认原始结果的形状。
///
/// 先经统一刷新入口替这张卡刷新一次，和别的额度命令守同样的规矩：`trigger` 为 `auto`、开了
/// 「只手动查询额度」时不查官方账号接口；快照还在复用窗口内不重查；`manual` 是用户点的刷新。
/// `read_only` 为真时不刷新，只读仓库里现有的快照（诊断信息用它，不因此多发请求）。
///
/// - `Ok(None)`：这张卡不查额度。
/// - `Ok(Some(..))`：查到了，或带着失败类别的失败（确定性失败照常写仓库，`view.status`
///   为 `failed` / `hidden`）。
/// - `Err`：供应商不存在，或这次取数以瞬时的传输层失败告终（仓库里上一次的结果不动；再用
///   `read_only` 读一次就是它）。
#[tauri::command(rename_all = "camelCase")]
pub async fn get_quota_view(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    app_type: String,
    provider_id: String,
    trigger: QuotaTrigger,
    read_only: Option<bool>,
) -> Result<Option<QuotaCardView>, String> {
    let app_type = AppType::from_str(&app_type)?;
    let provider = state
        .db
        .get_provider_by_id(&provider_id, &app_type)
        .map_err(|e| format!("Failed to get provider: {e}"))?
        .ok_or_else(|| format!("Provider {provider_id} not found"))?;
    let runtime = tauri::async_runtime::spawn_blocking(QuotaRuntime::load)
        .await
        .map_err(|e| format!("读取额度来源状态任务失败: {e}"))?;
    let Some(source) = quota::resolve(&app_type, &provider, &runtime) else {
        return Ok(None);
    };
    if !read_only.unwrap_or(false) {
        if let Some(request) = source.request() {
            let request = request.for_card(app_type.clone(), &provider_id);
            quota::refresh_interactive(&app, request, trigger).await?;
        }
    }
    Ok(Some(QuotaCardView {
        view: quota::view_for_card(&app_type, &provider, &runtime, &state.quota_store),
        source: source.summary(&app_type, &provider_id),
    }))
}

/// 额度诊断信息：「只手动查询额度」开没开、仓库里的快照、各卡解析到的来源。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaDiagnostics {
    /// 「只手动查询额度」开关
    pub manual_only: bool,
    /// 仓库里每个键的形状、两个时间戳、成败、失败类别、现在还展不展示；不带原始结果
    pub entries: Vec<QuotaEntrySummary>,
    /// 界面上显示着的各应用下，每张查额度的卡解析到的来源（不查额度的卡不列）
    pub sources: Vec<QuotaSourceSummary>,
}

/// 可见应用下每张查额度的卡解析到的来源，按应用、卡片的顺序。读不出供应商的应用跳过。
fn resolved_sources(state: &AppState, visible: &VisibleApps) -> Vec<QuotaSourceSummary> {
    let runtime = QuotaRuntime::load();
    AppType::all()
        .filter(|app| visible.is_visible(app))
        .flat_map(|app| {
            let providers = state.db.get_all_providers(&app).unwrap_or_default();
            providers
                .iter()
                .filter_map(|(id, provider)| {
                    Some(quota::resolve(&app, provider, &runtime)?.summary(&app, id))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// 诊断用：“托盘和主窗口显示不一样”“这张卡为什么不查”时先看这里——额度仓库里现在有哪些
/// 快照、各卡的额度来源解析成了什么、「只手动查询额度」开没开。不带原始结果。
#[tauri::command]
pub async fn quota_store_snapshot(state: State<'_, AppState>) -> Result<QuotaDiagnostics, String> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let settings = crate::settings::get_settings();
        QuotaDiagnostics {
            manual_only: settings.official_quota_manual_only,
            entries: state.quota_store.snapshot(),
            sources: resolved_sources(&state, &settings.visible_apps.unwrap_or_default()),
        }
    })
    .await
    .map_err(|e| format!("读取额度诊断信息任务失败: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Provider;
    use crate::services::quota::QuotaAccountService;
    use serde_json::json;
    use std::sync::Arc;

    fn provider(value: serde_json::Value) -> Provider {
        serde_json::from_value(value).expect("provider fixture")
    }

    /// 诊断里的来源：只列可见应用下查额度的卡，带键、展示种类、是不是官方接口；定不出账号
    /// （键为空）的也列；展示方式里的账号 id 不出现在键以外的地方。
    #[test]
    fn diagnostics_list_the_resolved_source_of_each_visible_card() {
        let state = AppState::new(Arc::new(crate::database::Database::memory().unwrap()));
        let relay = provider(json!({
            "id": "relay",
            "name": "Relay",
            "category": "third_party",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
            "meta": { "usage_script": {
                "enabled": true, "language": "javascript", "code": "", "templateType": "balance",
            } },
        }));
        let bound = provider(json!({
            "id": "official",
            "name": "Official",
            "category": "official",
            "settingsConfig": { "env": {} },
            "meta": { "authBinding": {
                "source": "managed_account",
                "authProvider": "claude_official",
                "accountId": "work-account:org-12345",
            } },
        }));
        let silent = provider(json!({
            "id": "silent",
            "name": "Silent",
            "category": "third_party",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://quiet.example.test" } },
        }));
        // 没绑账号的 WorkBuddy 官方卡：来源在，但定不出是哪个号
        let workbuddy = provider(json!({
            "id": "wb",
            "name": "WorkBuddy",
            "category": "official",
            "settingsConfig": {},
        }));
        for card in [&relay, &bound, &silent] {
            state.db.save_provider(&AppType::Claude, card).unwrap();
        }
        state
            .db
            .save_provider(&AppType::WorkBuddy, &workbuddy)
            .unwrap();
        state.db.save_provider(&AppType::Codex, &relay).unwrap();

        let visible = VisibleApps {
            codex: false,
            ..Default::default()
        };
        let mut sources = resolved_sources(&state, &visible);
        sources.sort_by(|a, b| (&a.app, &a.provider_id).cmp(&(&b.app, &b.provider_id)));

        let summary = |app: &str, id: &str, key, kind: &str, official_api| QuotaSourceSummary {
            app: app.to_string(),
            provider_id: id.to_string(),
            key,
            display_kind: kind.to_string(),
            official_api,
        };
        assert_eq!(
            sources,
            vec![
                summary(
                    "claude",
                    "official",
                    Some(QuotaSourceKey::account(
                        QuotaAccountService::Claude,
                        "work-account:org-12345"
                    )),
                    "claudeAccount",
                    true,
                ),
                summary(
                    "claude",
                    "relay",
                    Some(QuotaSourceKey::provider(AppType::Claude, "relay")),
                    "script",
                    false,
                ),
                summary("workbuddy", "wb", None, "workbuddy", true),
            ],
            "隐藏的应用、不查额度的卡不列"
        );
        let json = serde_json::to_value(&sources).unwrap();
        assert_eq!(json[0]["displayKind"], "claudeAccount");
        assert_eq!(json[0]["officialApi"], true);
        assert!(json[2]["key"].is_null());
        assert_eq!(
            json.to_string().matches("work-account:org-12345").count(),
            1,
            "账号 id 只在键里出现一次（界面打码后展示）"
        );
    }
}
