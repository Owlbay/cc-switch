use crate::app_config::AppType;
use crate::services::kimi_oauth::{
    KimiLoginPoll, KimiLoginStart, KimiOAuthManager, KimiOAuthStatus, KimiRegion,
};
use crate::services::quota::{self, QuotaAccountService, QuotaSourceKey, QuotaTrigger};
use crate::services::subscription::SubscriptionQuota;
use crate::store::AppState;
use tauri::State;

#[tauri::command]
pub async fn kimi_oauth_status(
    state: State<'_, KimiOAuthManager>,
) -> Result<KimiOAuthStatus, String> {
    state.status().await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_start(
    region: KimiRegion,
    account_id: Option<String>,
    state: State<'_, KimiOAuthManager>,
) -> Result<KimiLoginStart, String> {
    state.start(region, account_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_poll(
    flow_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<KimiLoginPoll, String> {
    state.poll(&flow_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_cancel(
    flow_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<bool, String> {
    Ok(state.cancel(&flow_id).await)
}

/// Separate accounts are deleted with their saved profile; Kimi's own default
/// login is only removed from the list.
#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_remove(
    account_id: String,
    state: State<'_, KimiOAuthManager>,
    app_state: State<'_, AppState>,
) -> Result<(), String> {
    // Listing Kimi providers writes native entries back to the database too.
    let _guard = app_state.proxy_service.lock_switch_for_app("kimi").await;
    let result = state
        .remove(&account_id, || {
            app_state.db.delete_provider(&AppType::Kimi, &account_id)?;
            Ok(())
        })
        .await;
    if result.is_ok() {
        quota::forget_account(
            &app_state.quota_store,
            QuotaAccountService::Kimi,
            &account_id,
        );
    }
    result
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_quota(
    app: tauri::AppHandle,
    account_id: String,
    trigger: Option<QuotaTrigger>,
) -> Result<SubscriptionQuota, String> {
    let key = QuotaSourceKey::account(QuotaAccountService::Kimi, account_id);
    let refreshed = quota::refresh_interactive(&app, key, trigger).await?;
    Ok(refreshed
        .raw
        .into_subscription()
        .unwrap_or_else(|| SubscriptionQuota::not_found("kimi_oauth")))
}

/// The account's current official model catalog, for editing its card.
#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_models(
    account_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    state.models(&account_id).await
}

#[tauri::command(rename_all = "camelCase")]
pub async fn kimi_oauth_use_account(
    account_id: String,
    state: State<'_, KimiOAuthManager>,
) -> Result<(), String> {
    state.use_account(&account_id).await
}
