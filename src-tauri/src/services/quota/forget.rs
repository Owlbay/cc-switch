//! 清快照：账号被删除 / 登出，或者卡片关掉、删掉了额度查询之后，仓库里对应的快照立即清除，
//! 不等下一次托盘重建。
//!
//! 账号键跨卡片、跨应用共用（授权中心的账号行也读它），所以只在账号本身没了时清；
//! 卡片这边只清这个应用自己的键：客户端登录、按供应商存的脚本结果。

use std::collections::HashSet;

use super::key::{QuotaAccountService, QuotaSourceKey};
use super::source::{resolve, QuotaRuntime};
use super::store::QuotaStore;
use crate::app_config::AppType;
use crate::provider::Provider;

/// 授权中心的一个账号被删除（或它的登录被移出列表）：清掉它的快照。
pub fn forget_account(store: &QuotaStore, service: QuotaAccountService, account_id: &str) {
    store.invalidate(&QuotaSourceKey::account(service, account_id));
    // 键里的账号 id 有的服务会去掉首尾空白再存
    let trimmed = account_id.trim();
    if trimmed != account_id {
        store.invalidate(&QuotaSourceKey::account(service, trimmed));
    }
}

/// 一个服务的账号全部登出：清掉这个服务下所有账号的快照。
pub fn forget_service_accounts(store: &QuotaStore, service: QuotaAccountService) {
    store.remove_where(
        |key| matches!(key, QuotaSourceKey::Account { service: owner, .. } if *owner == service),
    );
}

/// 客户端换了登录的号（授权中心切号、切到绑了别的号的卡）：客户端登录键下那份额度是
/// 上一个号的，立即清掉。开了「只手动查询额度」时没有自动查询来换掉它，不清就会一直显示
/// 上一个号的额度。
pub fn forget_client_login(store: &QuotaStore, app: &AppType) {
    store.invalidate(&QuotaSourceKey::client_login(app.clone()));
}

/// 一个应用的供应商改过或删过之后：这个应用下已经没有卡指向的快照清掉（关了用量查询、
/// 换成别的来源、卡被删）。`providers` 是这个应用现在的全部供应商。
///
/// 仍有别的卡在用的客户端登录键不动；账号键不在这里清（见 [`forget_account`]）。
pub fn forget_unused<'a>(
    store: &QuotaStore,
    app: &AppType,
    providers: impl IntoIterator<Item = &'a Provider>,
    runtime: &QuotaRuntime,
) {
    let in_use: HashSet<QuotaSourceKey> = providers
        .into_iter()
        .filter_map(|provider| resolve(app, provider, runtime)?.key)
        .collect();
    store.remove_where(|key| {
        let owner = match key {
            QuotaSourceKey::ClientLogin { app } | QuotaSourceKey::Provider { app, .. } => app,
            QuotaSourceKey::Account { .. } => return false,
        };
        owner == app && !in_use.contains(key)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::subscription::SubscriptionQuota;
    use serde_json::json;

    fn seed(store: &QuotaStore, key: &QuotaSourceKey) {
        match key.shape() {
            super::super::store::QuotaShape::Script => store.seed(
                key.clone(),
                crate::provider::UsageResult {
                    failure_kind: None,
                    success: true,
                    data: None,
                    error: None,
                },
            ),
            _ => store.seed(key.clone(), SubscriptionQuota::not_found("test")),
        }
    }

    fn account(service: QuotaAccountService, id: &str) -> QuotaSourceKey {
        QuotaSourceKey::account(service, id)
    }

    const ALL_SERVICES: [QuotaAccountService; 8] = [
        QuotaAccountService::Codex,
        QuotaAccountService::Claude,
        QuotaAccountService::Xai,
        QuotaAccountService::Agy,
        QuotaAccountService::Copilot,
        QuotaAccountService::Kimi,
        QuotaAccountService::Codebuddy,
        QuotaAccountService::Workbuddy,
    ];

    #[test]
    fn removing_an_account_drops_only_its_snapshot() {
        for service in ALL_SERVICES {
            let store = QuotaStore::new();
            let removed = account(service, "gone");
            let kept = account(service, "stays");
            let same_id_elsewhere = account(
                if service == QuotaAccountService::Codex {
                    QuotaAccountService::Claude
                } else {
                    QuotaAccountService::Codex
                },
                "gone",
            );
            for key in [&removed, &kept, &same_id_elsewhere] {
                seed(&store, key);
            }

            forget_account(&store, service, "gone");

            assert!(!store.contains(&removed), "{service:?}");
            assert!(store.contains(&kept), "{service:?}");
            assert!(store.contains(&same_id_elsewhere), "{service:?}");
        }
    }

    #[test]
    fn switching_the_client_login_drops_only_that_apps_client_login_snapshot() {
        let store = QuotaStore::new();
        let previous_login = QuotaSourceKey::client_login(AppType::Agy);
        let kept = [
            QuotaSourceKey::client_login(AppType::Claude),
            account(QuotaAccountService::Agy, "alice"),
            QuotaSourceKey::provider(AppType::Agy, "relay"),
        ];
        seed(&store, &previous_login);
        for key in &kept {
            seed(&store, key);
        }

        forget_client_login(&store, &AppType::Agy);

        assert!(!store.contains(&previous_login));
        for key in &kept {
            assert!(store.contains(key), "{key:?}");
        }
        // 本来就没有快照时再清一次也没事
        forget_client_login(&store, &AppType::Agy);
    }

    #[test]
    fn removing_an_account_also_drops_the_trimmed_key() {
        let store = QuotaStore::new();
        let key = account(QuotaAccountService::Claude, "work:org");
        seed(&store, &key);

        forget_account(&store, QuotaAccountService::Claude, " work:org ");

        assert!(!store.contains(&key));
    }

    #[test]
    fn signing_out_of_a_service_drops_all_its_accounts() {
        let store = QuotaStore::new();
        let codex_a = account(QuotaAccountService::Codex, "a");
        let codex_b = account(QuotaAccountService::Codex, "b");
        let xai = account(QuotaAccountService::Xai, "a");
        let client = QuotaSourceKey::client_login(AppType::Codex);
        for key in [&codex_a, &codex_b, &xai, &client] {
            seed(&store, key);
        }

        forget_service_accounts(&store, QuotaAccountService::Codex);

        assert!(!store.contains(&codex_a));
        assert!(!store.contains(&codex_b));
        assert!(store.contains(&xai));
        assert!(store.contains(&client));
    }

    /// 一张第三方卡，用量脚本开着或关着。
    fn script_card(id: &str, enabled: bool) -> Provider {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "category": "third_party",
            "settingsConfig": { "env": { "ANTHROPIC_BASE_URL": "https://relay.example.test" } },
            "meta": {
                "usage_script": { "enabled": enabled, "language": "javascript", "code": "" },
            },
        }))
        .expect("provider fixture")
    }

    /// 没绑账号的 Claude 官方卡，开着官方订阅额度查询：读客户端登录的额度。
    fn official_card(id: &str) -> Provider {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "category": "official",
            "settingsConfig": { "env": {} },
            "meta": {
                "usage_script": {
                    "enabled": true,
                    "language": "javascript",
                    "code": "",
                    "templateType": "official_subscription",
                },
            },
        }))
        .expect("provider fixture")
    }

    #[test]
    fn turning_a_cards_query_off_drops_its_provider_snapshot() {
        let runtime = QuotaRuntime::default();
        let store = QuotaStore::new();
        let on = script_card("on", true);
        let off = script_card("off", false);
        assert!(resolve(&AppType::Claude, &on, &runtime).is_some());
        assert!(resolve(&AppType::Claude, &off, &runtime).is_none());

        let on_key = QuotaSourceKey::provider(AppType::Claude, "on");
        let off_key = QuotaSourceKey::provider(AppType::Claude, "off");
        let deleted_key = QuotaSourceKey::provider(AppType::Claude, "deleted");
        let other_app = QuotaSourceKey::provider(AppType::Codex, "off");
        let bound_account = account(QuotaAccountService::Codex, "acct");
        for key in [&on_key, &off_key, &deleted_key, &other_app, &bound_account] {
            seed(&store, key);
        }

        forget_unused(&store, &AppType::Claude, [&on, &off], &runtime);

        assert!(store.contains(&on_key));
        assert!(!store.contains(&off_key));
        assert!(!store.contains(&deleted_key));
        // 别的应用、账号键不归这个应用的卡片管
        assert!(store.contains(&other_app));
        assert!(store.contains(&bound_account));
    }

    #[test]
    fn client_login_snapshot_goes_once_no_card_uses_it() {
        let runtime = QuotaRuntime::default();
        let store = QuotaStore::new();
        let client = QuotaSourceKey::client_login(AppType::Claude);
        let other_app = QuotaSourceKey::client_login(AppType::Codex);
        seed(&store, &client);
        seed(&store, &other_app);

        let official = official_card("official");
        let relay = script_card("relay", true);
        assert_eq!(
            resolve(&AppType::Claude, &official, &runtime).and_then(|source| source.key),
            Some(client.clone())
        );

        // 还有一张卡在查客户端登录的额度：别的卡改了不动它
        forget_unused(&store, &AppType::Claude, [&official, &relay], &runtime);
        assert!(store.contains(&client));

        // 那张卡删了，只剩第三方脚本卡
        forget_unused(&store, &AppType::Claude, [&relay], &runtime);

        assert!(!store.contains(&client));
        assert!(store.contains(&other_app));
    }
}
