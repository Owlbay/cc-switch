use std::str::FromStr;
use tauri::State;

use crate::app_config::AppType;
use crate::services::quota::{self, QuotaEntrySummary, QuotaRequest, QuotaSourceKey, QuotaTrigger};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;

/// 查询官方订阅额度
///
/// 读取 CLI 工具已有的 OAuth 凭据并调用官方 API 获取使用额度，经统一刷新入口取数：结果先
/// 写额度仓库，再 emit `usage-cache-updated`（前端 React Query 与托盘共享同一份最新数据），
/// 再通知托盘刷新。`trigger` 为 `auto` 是界面自己发起的（挂载、定时），开了「只手动查询
/// 额度」时不取数、返回现有快照；`manual` 是用户点的刷新。
/// - `Ok`（成功或确定性失败）带着失败类别返回；确定性失败覆盖仓库里的旧额度，托盘据此
///   收掉数字。瞬时失败（上游 5xx / 429）仓库里留着上一次成功的结果。
/// - `Err`（传输层失败）在仓库里记一次瞬时失败、不 emit：前端 react-query reject 保留
///   上次 data（emit 失败快照会经 `useUsageCacheBridge` 盲写回 query 缓存，抹掉旧值）。
#[tauri::command]
pub async fn get_subscription_quota(
    app: tauri::AppHandle,
    tool: String,
    trigger: Option<QuotaTrigger>,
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

/// 诊断用：额度仓库里现在有哪些快照（来源键、形状、两个时间戳、成败、失败类别）。
/// 不带原始结果；“托盘和主窗口显示不一样”时先看这里。
#[tauri::command]
pub fn quota_store_snapshot(state: State<'_, AppState>) -> Vec<QuotaEntrySummary> {
    state.quota_store.snapshot()
}
