//! 额度来源解析：一张供应商卡的额度属于谁、界面该用哪种方式展示，或者这张卡不查额度。
//!
//! 这张卡是谁的（官方卡、绑的账号、Copilot 反代卡……）由 `provider_identity::identify`
//! 定；这里在那份身份之上加用量开关、模板和间隔，得出来源。供应商卡片经
//! `get_provider_cards` 命令连同身份一起拿结果，托盘、脚本查询的写仓库处直接调
//! [`resolve`]；`tests::quota_source_is_resolved_only_here` 会在别的文件自己按用量配置、
//! 模板名判断来源时让构建失败。

use serde::Serialize;

use super::key::{QuotaAccountService, QuotaSourceKey};
use super::refresh::QuotaRequest;
use crate::app_config::AppType;
use crate::provider::usage_template::{
    GITHUB_COPILOT as TEMPLATE_GITHUB_COPILOT,
    OFFICIAL_SUBSCRIPTION as TEMPLATE_OFFICIAL_SUBSCRIPTION, TOKEN_PLAN as TEMPLATE_TOKEN_PLAN,
};
use crate::provider::{Provider, UsageScript};
use crate::provider_identity::{
    identify, AccountUnresolved, CardAccount, CardIdentity, CardKind, UsageTemplates,
};

/// 默认查额度、卡上又没存间隔的卡多久自动查一次（分钟）：绑了账号的官方卡（Codex、
/// Claude、Grok），以及没有用量开关、恒查的那几种（Copilot、Codex OAuth、xAI OAuth、
/// Kimi、WorkBuddy）。
const DEFAULT_AUTO_QUERY_MINUTES: u64 = 5;

/// 解析要用到的运行时状态：各授权中心的默认账号、Copilot CLI 和 agy 当前登录、平台能不能
/// 切 agy 的号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaRuntime {
    pub codex_default_account: Option<String>,
    pub copilot_default_account: Option<String>,
    pub xai_default_account: Option<String>,
    /// Copilot CLI 当前登录在授权中心里对应的账号；没登录或授权中心里没有这个号时为 `None`
    pub copilot_cli_account: Option<String>,
    /// Copilot CLI 当前登录的 GitHub 用户名；CLI 没登录为 `None`
    pub copilot_cli_login: Option<String>,
    /// agy 当前登录在授权中心里对应的账号（最近一次读钥匙串得到的）；还没读过或没登录时
    /// 为 `None`
    pub agy_current_account: Option<String>,
    /// 能不能切 agy 的全局登录；不能切的平台不按账号查 Antigravity 额度
    pub agy_can_switch: bool,
}

impl Default for QuotaRuntime {
    /// 授权中心里一个账号都没有时的状态；平台能不能切号不随账号变。
    fn default() -> Self {
        Self {
            codex_default_account: None,
            copilot_default_account: None,
            xai_default_account: None,
            copilot_cli_account: None,
            copilot_cli_login: None,
            agy_current_account: None,
            agy_can_switch: crate::services::agy_account::keychain::supported(),
        }
    }
}

impl QuotaRuntime {
    /// 从磁盘读当前状态（几个小文件，不碰钥匙串、不发请求）。
    pub fn load() -> Self {
        Self::load_from(&crate::config::get_app_config_dir())
    }

    /// `data_dir` 是授权中心各账号表所在的目录。
    pub fn load_from(data_dir: &std::path::Path) -> Self {
        use crate::proxy::providers::{codex_oauth_auth, copilot_auth, xai_oauth_auth};

        let cli_login = crate::commands::copilot_cli_login();
        Self {
            codex_default_account: codex_oauth_auth::labels_on_disk(data_dir).1,
            copilot_default_account: copilot_auth::labels_on_disk(data_dir).1,
            xai_default_account: xai_oauth_auth::labels_on_disk(data_dir).1,
            copilot_cli_account: cli_login.as_ref().and_then(|(login, domain)| {
                copilot_auth::account_id_on_disk(data_dir, login, domain)
            }),
            copilot_cli_login: cli_login.map(|(login, _)| login),
            // 内存里最后一次读到的，不碰钥匙串
            agy_current_account: crate::services::agy_account::last_known_status()
                .and_then(|status| status.current_account_id),
            ..Self::default()
        }
    }
}

/// 界面用哪种方式展示这份额度。带 `account_id` 的是卡上绑定的账号；`None` 表示没绑，
/// 跟授权中心的默认账号。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum QuotaDisplay {
    /// GitHub Copilot CLI 官方卡。`account_id` 是要查的号：卡上绑的，没绑时是 Copilot CLI
    /// 当前登录在授权中心里对应的号。定不出账号（`None`）时界面说明原因：`cli_login` 是
    /// CLI 当前登录的用户名（这个号不在授权中心），CLI 没登录时也为 `None`
    CopilotCli {
        account_id: Option<String>,
        cli_login: Option<String>,
    },
    /// Copilot 反代卡
    Copilot { account_id: Option<String> },
    /// 授权中心的 ChatGPT 账号（绑了账号的 Codex 官方卡、Codex OAuth 卡）
    CodexAccount { account_id: Option<String> },
    /// 授权中心的 xAI 账号（绑了账号的 Grok 官方卡、xAI OAuth 卡）
    XaiAccount { account_id: Option<String> },
    /// WorkBuddy 官方登录卡，`account_id` 是卡上绑定的账号
    Workbuddy { account_id: Option<String> },
    /// CodeBuddy 官方登录卡
    Codebuddy { account_id: Option<String> },
    /// Kimi 官方账号卡：账号 id 就是供应商 id
    Kimi { account_id: String },
    /// 绑了账号的 Claude 官方卡
    ClaudeAccount { account_id: String },
    /// 绑了账号的 Antigravity 官方卡
    AgyAccount { account_id: String },
    /// 客户端自己的登录（官方订阅）
    ClientLogin,
    /// 第三方余额 / 套餐 / 自定义脚本。`multi_plan`：结果有多个套餐时卡片可以展开
    Script { multi_plan: bool },
}

/// 一张卡的额度来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSource {
    /// 快照在仓库里的键。额度属于授权中心的账号、但授权中心里还定不出是哪个号时为 `None`
    /// （不编造账号 id），这时仓库里没有它的快照。
    pub key: Option<QuotaSourceKey>,
    pub display: QuotaDisplay,
    /// 展示组件定时重查的间隔（分钟），每种卡都给出具体数值，界面不另设默认；0 表示不
    /// 定时重查。
    pub auto_query_minutes: u64,
    /// 卡上用量配置里存的间隔，托盘面板补查脚本额度时用
    #[serde(skip)]
    configured_minutes: Option<u64>,
    /// 卡上的用量模板经脚本查询路径打的是哪个官方账号接口；不是这两种模板时为 `None`
    #[serde(skip)]
    official_template: Option<OfficialTemplate>,
    /// 卡上绑定的 GitHub 账号（原样）：脚本查询路径替 Copilot 模板取数时用，没绑为 `None`
    #[serde(skip)]
    copilot_binding: Option<String>,
}

/// 诊断用：一张卡解析到的额度来源，只有分类信息——键（界面打码后才展示）、展示方式的种类、
/// 查的是不是官方账号接口。不带展示方式里的账号 id、间隔等。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSourceSummary {
    pub app: String,
    pub provider_id: String,
    /// 额度属于授权中心的账号、但还定不出是哪个号时为 `None`
    pub key: Option<QuotaSourceKey>,
    pub display_kind: String,
    pub official_api: bool,
}

impl QuotaSource {
    /// 这份来源的诊断摘要。
    pub fn summary(&self, app: &AppType, provider_id: &str) -> QuotaSourceSummary {
        // 展示方式的种类就是它序列化后的 `kind`，和界面登记表用的是同一个名字
        let display_kind = serde_json::to_value(&self.display)
            .ok()
            .and_then(|display| display.get("kind")?.as_str().map(str::to_string))
            .unwrap_or_default();
        QuotaSourceSummary {
            app: app.as_str().to_string(),
            provider_id: provider_id.to_string(),
            key: self.key.clone(),
            display_kind,
            official_api: self.queries_official_api(),
        }
    }
}

/// 用量模板里经脚本查询路径、实际查官方账号接口的两种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OfficialTemplate {
    /// 开着的官方订阅模板：查客户端自己的登录或授权中心的 xAI 账号
    Subscription,
    /// Copilot 模板、Copilot 反代卡：查 GitHub 账号的 Copilot 额度
    Copilot,
}

impl QuotaSource {
    /// 这张卡的额度查询打的是不是官方账号的接口（「只手动查询额度」只拦这种）。账号、客户端
    /// 登录的键一定是；按供应商存的键里也有：授权中心里定不出账号时回退到脚本路径的官方
    /// 订阅模板、Copilot，以及非官方卡上存着的这两种模板。
    pub fn queries_official_api(&self) -> bool {
        !matches!(self.key, Some(QuotaSourceKey::Provider { .. }))
            || self.official_template.is_some()
    }

    /// 卡上开着官方订阅模板：脚本查询路径查的是官方订阅额度，不跑第三方脚本。
    pub fn runs_official_subscription_template(&self) -> bool {
        self.official_template == Some(OfficialTemplate::Subscription)
    }

    /// 刷新这个来源用的请求（带着查的是不是官方接口、这份来源本身）；仓库里没有键的来源
    /// 为 `None`。
    pub fn request(&self) -> Option<QuotaRequest> {
        let key = self.key.clone()?;
        Some(QuotaRequest::new(key).resolved(self))
    }

    /// 脚本查询路径替这张卡查 Copilot 额度时指定哪个 GitHub 账号：卡上绑定的那个；`None`
    /// 是授权中心的默认账号。（能定出账号的 Copilot 卡按账号键取数，不经脚本查询路径。）
    pub fn script_copilot_account(&self) -> Option<&str> {
        self.copilot_binding.as_deref()
    }

    /// 这张卡的额度属于授权中心的 xAI 账号（xAI OAuth 卡、绑了账号的 Grok 官方卡）。
    pub fn belongs_to_xai_account(&self) -> bool {
        matches!(self.display, QuotaDisplay::XaiAccount { .. })
    }

    /// 解析出的 xAI 账号；授权中心里定不出是哪个号时为 `None`。
    pub fn xai_account(&self) -> Option<&str> {
        match &self.key {
            Some(QuotaSourceKey::Account {
                service: QuotaAccountService::Xai,
                account_id,
            }) => Some(account_id),
            _ => None,
        }
    }

    /// 托盘面板替不在用的卡补查额度的间隔（分钟）：只补查按供应商存的来源（余额、套餐、
    /// 脚本）和 Copilot 账号，其余返回 `None`；0 表示这张卡关了自动查询。卡上存了间隔的
    /// 按存的；Copilot 反代卡没有用量配置（入口已隐藏），照卡片自己的间隔。
    pub fn panel_refresh_minutes(&self) -> Option<u64> {
        let refreshed_by_panel = matches!(
            self.key,
            Some(QuotaSourceKey::Provider { .. })
                | Some(QuotaSourceKey::Account {
                    service: QuotaAccountService::Copilot,
                    ..
                })
        );
        if !refreshed_by_panel {
            return None;
        }
        let fallback = match self.display {
            QuotaDisplay::Copilot { .. } => self.auto_query_minutes,
            _ => 0,
        };
        Some(self.configured_minutes.unwrap_or(fallback))
    }
}

/// 这张卡的额度来源；`None` 表示不查额度。
///
/// 这张卡是谁的由 [`identify`] 定，这里只在它之上加用量开关、模板和间隔。几条必须保持的
/// 约束：
/// - 绑了账号的卡只对应那个账号的键，读不到也不回退到客户端登录或供应商脚本（#7267）。
/// - 绑了账号的 Codex / Claude / Grok 官方卡默认查，直到用户明确关掉；Antigravity 官方卡
///   （绑没绑号都算）没存过用量配置时也默认查官方额度；其余没绑号的官方卡要开了官方订阅
///   额度才查。
/// - Copilot 反代卡、Codex OAuth 卡、xAI OAuth 卡没有用量开关（入口已隐藏），恒查。
/// - 不能切号的平台不按账号查 Antigravity 额度。
pub fn resolve(app: &AppType, provider: &Provider, runtime: &QuotaRuntime) -> Option<QuotaSource> {
    resolve_identified(app, provider, &identify(app, provider, runtime))
}

/// 同 [`resolve`]，身份已经算好时用：卡片的身份和额度来源出自同一份 [`CardIdentity`]。
pub fn resolve_identified(
    app: &AppType,
    provider: &Provider,
    identity: &CardIdentity,
) -> Option<QuotaSource> {
    let script: Option<&UsageScript> = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.usage_script.as_ref());
    let enabled = script.map(|script| script.enabled);
    let template = script.and_then(|script| script.template_type.as_deref());
    let configured_minutes = script.and_then(|script| script.auto_query_interval);

    // 脚本查询路径对这两种模板不跑脚本，直接查官方账号接口：Copilot 模板和 Copilot 反代卡
    // （含只按旧地址认出来的）不看开关，官方订阅模板要开着
    let official_template = if identity.script_path_queries_copilot() {
        Some(OfficialTemplate::Copilot)
    } else if enabled == Some(true) && template == Some(TEMPLATE_OFFICIAL_SUBSCRIPTION) {
        Some(OfficialTemplate::Subscription)
    } else {
        None
    };

    let source = |key: Option<QuotaSourceKey>, display, auto_query_minutes| {
        Some(QuotaSource {
            key,
            display,
            auto_query_minutes,
            configured_minutes,
            official_template,
            copilot_binding: identity.script_copilot_binding().map(str::to_string),
        })
    };
    let account_key = |account: &CardAccount| {
        account
            .account_id
            .as_ref()
            .map(|id| QuotaSourceKey::account(account.service, id))
    };
    let bound_raw = |account: &CardAccount| account.bound_raw().map(str::to_string);
    // 账号归属已定、但授权中心里一个账号都没有：沿用脚本路径（不编账号 id）
    let script_fallback_key = || {
        (enabled == Some(true)
            && (!provider.has_official_category()
                || template == Some(TEMPLATE_OFFICIAL_SUBSCRIPTION)))
        .then(|| QuotaSourceKey::provider(app.clone(), &provider.id))
    };
    // 绑了账号的官方卡默认查额度，直到用户明确关掉（含没存过开关的旧卡）
    let usage_enabled = enabled.unwrap_or(identity.usage.default_enabled);
    let bound_minutes = configured_minutes.unwrap_or(DEFAULT_AUTO_QUERY_MINUTES);

    // Copilot 反代卡（含类型已改、用量模板还留着 Copilot 的旧卡）：恒显示 Copilot 额度
    // （#10106），不管副标题按哪种卡写
    if let Some(account) = identity.copilot_proxy_account() {
        return source(
            account_key(account)
                // 定不出账号时仍走 Copilot 查询路径，结果按供应商存
                .or_else(|| Some(QuotaSourceKey::provider(app.clone(), &provider.id))),
            QuotaDisplay::Copilot {
                account_id: bound_raw(account),
            },
            DEFAULT_AUTO_QUERY_MINUTES,
        );
    }

    match (identity.kind, identity.account.as_ref()) {
        // 绑了授权中心账号的默认显示，没绑的默认不显示（打开后跟着 CLI 当前登录）
        (CardKind::CopilotCliOfficial, Some(account)) => {
            if !usage_enabled {
                return None;
            }
            let cli_login = match &account.unresolved {
                Some(AccountUnresolved::ClientAccountNotInAuthCenter { login }) => {
                    Some(login.clone())
                }
                _ => None,
            };
            source(
                account_key(account),
                QuotaDisplay::CopilotCli {
                    account_id: account.account_id.clone(),
                    cli_login,
                },
                DEFAULT_AUTO_QUERY_MINUTES,
            )
        }
        (CardKind::CodexAccount, Some(account)) => {
            if !usage_enabled {
                return None;
            }
            source(
                account_key(account),
                QuotaDisplay::CodexAccount {
                    account_id: bound_raw(account),
                },
                bound_minutes,
            )
        }
        // Codex OAuth 卡没有用量配置入口，不读卡上存的间隔
        (CardKind::CodexOAuth, Some(account)) => source(
            account_key(account).or_else(script_fallback_key),
            QuotaDisplay::CodexAccount {
                account_id: bound_raw(account),
            },
            DEFAULT_AUTO_QUERY_MINUTES,
        ),
        (CardKind::GrokAccount, Some(account)) => {
            if !usage_enabled {
                return None;
            }
            source(
                account_key(account),
                QuotaDisplay::XaiAccount {
                    account_id: bound_raw(account),
                },
                bound_minutes,
            )
        }
        // xAI OAuth 卡在哪个应用下都按 xAI 账号取（#9899）；没有用量配置入口，不读卡上
        // 存的间隔
        (CardKind::XaiOAuth, Some(account)) => source(
            account_key(account).or_else(script_fallback_key),
            QuotaDisplay::XaiAccount {
                account_id: bound_raw(account),
            },
            DEFAULT_AUTO_QUERY_MINUTES,
        ),
        (CardKind::WorkbuddyOfficial, Some(account)) => source(
            account_key(account),
            QuotaDisplay::Workbuddy {
                account_id: account.account_id.clone(),
            },
            DEFAULT_AUTO_QUERY_MINUTES,
        ),
        (CardKind::CodebuddyOfficial, Some(account)) => source(
            account_key(account),
            QuotaDisplay::Codebuddy {
                account_id: account.account_id.clone(),
            },
            // 打开时查一次，不定时重查
            0,
        ),
        (CardKind::KimiOfficial, Some(account)) => source(
            account_key(account),
            QuotaDisplay::Kimi {
                account_id: account.account_id.clone()?,
            },
            DEFAULT_AUTO_QUERY_MINUTES,
        ),
        (CardKind::ClaudeAccount, Some(account)) => {
            if !usage_enabled {
                return None;
            }
            source(
                account_key(account),
                QuotaDisplay::ClaudeAccount {
                    account_id: account.account_id.clone()?,
                },
                bound_minutes,
            )
        }
        _ => {
            let minutes = configured_minutes.unwrap_or(0);
            if identity.official {
                // 官方卡只有开了官方订阅额度才查，不跑第三方脚本。Antigravity 官方卡没存过
                // 用量配置时默认查，用户存过（关掉、或换了模板）就按存的来
                let agy_defaults_on = *app == AppType::Agy && script.is_none();
                if !(app.spec().official_subscription
                    && (agy_defaults_on
                        || (usage_enabled && template == Some(TEMPLATE_OFFICIAL_SUBSCRIPTION))))
                {
                    return None;
                }
                // 绑了号的 Antigravity 官方卡按那个号查，其余读客户端自己的登录
                let agy_bound = identity
                    .account_of(CardKind::AgyOfficial)
                    .filter(|account| account.is_explicit())
                    .and_then(|account| account.account_id.clone());
                return match agy_bound {
                    Some(account_id) => source(
                        Some(QuotaSourceKey::account(
                            QuotaAccountService::Agy,
                            &account_id,
                        )),
                        QuotaDisplay::AgyAccount { account_id },
                        minutes,
                    ),
                    None => source(
                        Some(QuotaSourceKey::client_login(app.clone())),
                        QuotaDisplay::ClientLogin,
                        minutes,
                    ),
                };
            }
            if !usage_enabled {
                return None;
            }
            source(
                Some(QuotaSourceKey::provider(app.clone(), &provider.id)),
                QuotaDisplay::Script {
                    // 官方订阅模板的额度窗口、Coding Plan 的档位不按普通多套餐展开
                    multi_plan: !matches!(
                        template,
                        Some(TEMPLATE_OFFICIAL_SUBSCRIPTION | TEMPLATE_TOKEN_PLAN)
                    ),
                },
                minutes,
            )
        }
    }
}

/// 用量配置弹窗里「测试」查的来源：把这张卡的额度查询打开（还没保存）之后它会查的那份。
/// 官方卡是官方订阅额度，Copilot 的卡是 Copilot 额度。别的卡「测试」拿表单里还没保存的值
/// 试查，不属于哪个来源，为 `None`——除非卡上存着这两种模板：那时「测试」直接查这个应用
/// 的客户端登录 / 卡上绑的 GitHub 账号（不看卡上存的开关）。
pub fn resolve_as_enabled(
    app: &AppType,
    provider: &Provider,
    runtime: &QuotaRuntime,
) -> Option<QuotaSource> {
    let saved = provider
        .meta
        .as_ref()
        .and_then(|meta| meta.usage_script.as_ref());
    let identity = identify(app, provider, runtime);
    let template = match identity.usage.templates {
        UsageTemplates::Copilot => TEMPLATE_GITHUB_COPILOT,
        UsageTemplates::OfficialSubscription => TEMPLATE_OFFICIAL_SUBSCRIPTION,
        UsageTemplates::Script => {
            let (key, display) = match saved.and_then(|script| script.template_type.as_deref()) {
                Some(TEMPLATE_OFFICIAL_SUBSCRIPTION) => (
                    Some(QuotaSourceKey::client_login(app.clone())),
                    QuotaDisplay::ClientLogin,
                ),
                Some(TEMPLATE_GITHUB_COPILOT) => {
                    let binding = identity
                        .script_copilot_binding()
                        .filter(|id| !id.trim().is_empty());
                    (
                        binding.map(|id| QuotaSourceKey::account(QuotaAccountService::Copilot, id)),
                        QuotaDisplay::Copilot {
                            account_id: binding.map(str::to_string),
                        },
                    )
                }
                _ => return None,
            };
            return Some(QuotaSource {
                key,
                display,
                auto_query_minutes: 0,
                configured_minutes: None,
                official_template: None,
                copilot_binding: None,
            });
        }
    };
    let mut enabled = provider.clone();
    let script = enabled
        .meta
        .get_or_insert_with(Default::default)
        .usage_script
        .get_or_insert_with(blank_usage_script);
    script.enabled = true;
    script.template_type = Some(template.to_string());
    resolve(app, &enabled, runtime)
}

/// 一份什么都没填的用量配置。
fn blank_usage_script() -> UsageScript {
    UsageScript {
        enabled: false,
        language: "javascript".to_string(),
        code: String::new(),
        timeout: None,
        api_key: None,
        base_url: None,
        access_token: None,
        user_id: None,
        template_type: None,
        auto_query_interval: None,
        coding_plan_provider: None,
        access_key_id: None,
        secret_access_key: None,
        team_organization_id: None,
        team_project_id: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const CODEX: QuotaAccountService = QuotaAccountService::Codex;
    const CLAUDE: QuotaAccountService = QuotaAccountService::Claude;
    const XAI: QuotaAccountService = QuotaAccountService::Xai;
    const AGY: QuotaAccountService = QuotaAccountService::Agy;
    const COPILOT: QuotaAccountService = QuotaAccountService::Copilot;

    /// 授权中心里每家都有默认账号、Copilot CLI 登着 `gh-cli`、平台能切 agy 的号。
    fn signed_in() -> QuotaRuntime {
        QuotaRuntime {
            codex_default_account: Some("cx-default".into()),
            copilot_default_account: Some("gh-default".into()),
            xai_default_account: Some("xai-default".into()),
            copilot_cli_account: Some("gh-cli".into()),
            copilot_cli_login: Some("octo".into()),
            agy_current_account: Some("agy-current".into()),
            agy_can_switch: true,
        }
    }

    /// 授权中心里一个账号都没有。
    fn signed_out() -> QuotaRuntime {
        QuotaRuntime {
            codex_default_account: None,
            copilot_default_account: None,
            xai_default_account: None,
            copilot_cli_account: None,
            copilot_cli_login: None,
            agy_current_account: None,
            agy_can_switch: true,
        }
    }

    fn binding(auth_provider: &str, account_id: &str) -> Value {
        json!({ "source": "managed_account", "authProvider": auth_provider, "accountId": account_id })
    }

    fn script(enabled: bool, template: &str) -> Value {
        json!({ "enabled": enabled, "language": "javascript", "code": "", "templateType": template })
    }

    fn official_script(enabled: bool) -> Value {
        script(enabled, TEMPLATE_OFFICIAL_SUBSCRIPTION)
    }

    /// 一张卡：`category`、`settingsConfig`，`meta` 里按需放 `providerType` / `authBinding` /
    /// `usage_script`（`null` 的项当没有）。
    fn card(category: Option<&str>, settings: Value, meta: Value) -> Provider {
        serde_json::from_value(json!({
            "id": "card",
            "name": "Card",
            "category": category,
            "settingsConfig": settings,
            "meta": meta,
        }))
        .expect("provider fixture")
    }

    fn account(service: QuotaAccountService, id: &str) -> Option<QuotaSourceKey> {
        Some(QuotaSourceKey::account(service, id))
    }

    fn client_login(app: AppType) -> Option<QuotaSourceKey> {
        Some(QuotaSourceKey::client_login(app))
    }

    fn provider_key(app: AppType) -> Option<QuotaSourceKey> {
        Some(QuotaSourceKey::provider(app, "card"))
    }

    fn id(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    /// 期望的来源：(仓库键, 展示方式, 展示组件定时重查的间隔（分钟）)；`None` 表示不查。
    type Expected = Option<(Option<QuotaSourceKey>, QuotaDisplay, u64)>;

    struct Case {
        name: &'static str,
        app: AppType,
        provider: Provider,
        runtime: QuotaRuntime,
        expected: Expected,
    }

    fn case(
        name: &'static str,
        app: AppType,
        provider: Provider,
        runtime: QuotaRuntime,
        expected: Expected,
    ) -> Case {
        Case {
            name,
            app,
            provider,
            runtime,
            expected,
        }
    }

    fn check(cases: Vec<Case>) {
        for case in cases {
            let actual = resolve(&case.app, &case.provider, &case.runtime)
                .map(|source| (source.key, source.display, source.auto_query_minutes));
            assert_eq!(actual, case.expected, "{}", case.name);
        }
    }

    const THIRD_PARTY: Option<&str> = Some("third_party");
    const OFFICIAL: Option<&str> = Some("official");

    fn claude_relay() -> Value {
        json!({ "env": { "ANTHROPIC_BASE_URL": "https://relay.example", "ANTHROPIC_AUTH_TOKEN": "sk" } })
    }

    fn codex_relay() -> Value {
        json!({ "auth": { "OPENAI_API_KEY": "sk-test" }, "config": "" })
    }

    #[test]
    fn copilot_cli_official_card_follows_its_binding_or_the_cli_login() {
        let official = || json!({ "env": { "COPILOT_MODEL": "gpt-5" } });
        // 定下了账号：展示方式里带着它，和仓库键是同一个号
        let cli = |key: Option<QuotaSourceKey>| {
            let account_id = match &key {
                Some(QuotaSourceKey::Account { account_id, .. }) => Some(account_id.clone()),
                _ => None,
            };
            Some((
                key,
                QuotaDisplay::CopilotCli {
                    account_id,
                    cli_login: None,
                },
                5,
            ))
        };
        let cli_not_in_auth_center = QuotaRuntime {
            copilot_cli_login: Some("octo".into()),
            ..signed_out()
        };
        check(vec![
            case(
                "绑了账号：默认显示，按绑定的号",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "authBinding": binding("github_copilot", " gh-1 ") }),
                ),
                signed_in(),
                cli(account(COPILOT, "gh-1")),
            ),
            case(
                "旧字段 githubAccountId 也算绑定",
                AppType::Copilot,
                card(None, official(), json!({ "githubAccountId": "gh-old" })),
                signed_in(),
                cli(account(COPILOT, "gh-old")),
            ),
            case(
                "绑了账号但关掉了",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "authBinding": binding("github_copilot", "gh-1"), "usage_script": script(false, "custom") }),
                ),
                signed_in(),
                None,
            ),
            case(
                "没绑账号：默认不显示",
                AppType::Copilot,
                card(OFFICIAL, official(), json!({})),
                signed_in(),
                None,
            ),
            case(
                "没绑账号、打开了：跟 Copilot CLI 当前登录",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": script(true, "custom") }),
                ),
                signed_in(),
                cli(account(COPILOT, "gh-cli")),
            ),
            case(
                "没绑账号、打开了，CLI 没登录：照样画（组件自己提示），仓库里没有键",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": script(true, "custom") }),
                ),
                signed_out(),
                cli(None),
            ),
            case(
                "没绑账号、打开了，CLI 登着的号不在授权中心：带上用户名，界面据此说明",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": script(true, "custom") }),
                ),
                cli_not_in_auth_center.clone(),
                Some((
                    None,
                    QuotaDisplay::CopilotCli {
                        account_id: None,
                        cli_login: Some("octo".into()),
                    },
                    5,
                )),
            ),
            case(
                "绑了账号：不管 CLI 登着谁，查绑定的号，不带 CLI 的用户名",
                AppType::Copilot,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "authBinding": binding("github_copilot", "gh-1") }),
                ),
                cli_not_in_auth_center,
                cli(account(COPILOT, "gh-1")),
            ),
            case(
                "自带模型卡不是官方卡：按脚本",
                AppType::Copilot,
                card(
                    None,
                    json!({ "provider": { "type": "openai", "baseUrl": "https://relay.example" } }),
                    json!({ "usage_script": script(true, "custom") }),
                ),
                signed_in(),
                Some((
                    provider_key(AppType::Copilot),
                    QuotaDisplay::Script { multi_plan: true },
                    0,
                )),
            ),
            case(
                "旧形状的自带模型卡（COPILOT_PROVIDER_BASE_URL）同样不是官方卡",
                AppType::Copilot,
                card(
                    None,
                    json!({ "env": { "COPILOT_PROVIDER_BASE_URL": "https://relay.example" } }),
                    json!({ "authBinding": binding("github_copilot", "gh-1") }),
                ),
                signed_in(),
                None,
            ),
        ]);
    }

    #[test]
    fn copilot_proxy_card_always_shows_its_github_account() {
        let copilot = |account_id: Option<&str>| QuotaDisplay::Copilot {
            account_id: account_id.map(str::to_string),
        };
        check(vec![
            case(
                "没存用量配置也显示（#10106），按绑定的号",
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    claude_relay(),
                    json!({ "providerType": "github_copilot", "authBinding": binding("github_copilot", "gh-1") }),
                ),
                signed_in(),
                Some((account(COPILOT, "gh-1"), copilot(Some("gh-1")), 5)),
            ),
            case(
                "没绑账号：授权中心的默认账号",
                AppType::Codex,
                card(
                    THIRD_PARTY,
                    codex_relay(),
                    json!({ "providerType": "github_copilot" }),
                ),
                signed_in(),
                Some((account(COPILOT, "gh-default"), copilot(None), 5)),
            ),
            case(
                "只有用量模板是 github_copilot 的卡也算",
                AppType::GrokBuild,
                card(
                    THIRD_PARTY,
                    json!({ "config": "" }),
                    json!({ "usage_script": script(false, TEMPLATE_GITHUB_COPILOT) }),
                ),
                signed_in(),
                Some((account(COPILOT, "gh-default"), copilot(None), 5)),
            ),
            case(
                "一个 GitHub 账号都没有：不编 id，结果按供应商存",
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    claude_relay(),
                    json!({ "providerType": "github_copilot" }),
                ),
                signed_out(),
                Some((provider_key(AppType::Claude), copilot(None), 5)),
            ),
            case(
                "只有旧 URL、没写 providerType 的卡：卡片不当 Copilot 卡，没开脚本就不查",
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } }),
                    json!({}),
                ),
                signed_in(),
                None,
            ),
        ]);
    }

    #[test]
    fn chatgpt_account_cards_resolve_to_the_codex_account() {
        let official_codex = || json!({ "auth": {}, "config": "" });
        let codex = |account_id: Option<&str>| QuotaDisplay::CodexAccount {
            account_id: account_id.map(str::to_string),
        };
        let bound = |script: Value| {
            card(
                OFFICIAL,
                official_codex(),
                json!({ "authBinding": binding("codex_oauth", " acct-1 "), "usage_script": script }),
            )
        };
        let oauth = |meta: Value| card(THIRD_PARTY, claude_relay(), meta);
        check(vec![
            case(
                "绑了账号的 Codex 官方卡：没存开关也查，间隔默认 5 分钟",
                AppType::Codex,
                bound(Value::Null),
                signed_in(),
                Some((account(CODEX, "acct-1"), codex(Some(" acct-1 ")), 5)),
            ),
            case(
                "用卡上存的间隔",
                AppType::Codex,
                bound(
                    json!({ "enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 15 }),
                ),
                signed_in(),
                Some((account(CODEX, "acct-1"), codex(Some(" acct-1 ")), 15)),
            ),
            case(
                "明确关掉就不查",
                AppType::Codex,
                bound(official_script(false)),
                signed_in(),
                None,
            ),
            case(
                "早期没有 category 的绑号卡按身份认",
                AppType::Codex,
                card(
                    None,
                    official_codex(),
                    json!({ "authBinding": binding("codex_oauth", "acct-1") }),
                ),
                signed_in(),
                Some((account(CODEX, "acct-1"), codex(Some("acct-1")), 5)),
            ),
            case(
                "没绑账号的官方卡是 Codex CLI 自己的登录：开了官方订阅才查",
                AppType::Codex,
                card(
                    OFFICIAL,
                    official_codex(),
                    json!({ "usage_script": official_script(true) }),
                ),
                signed_in(),
                Some((client_login(AppType::Codex), QuotaDisplay::ClientLogin, 0)),
            ),
            case(
                "没绑账号、预设里带着 providerType 也不回落到授权中心默认账号",
                AppType::Codex,
                card(
                    OFFICIAL,
                    official_codex(),
                    json!({ "providerType": "codex_oauth" }),
                ),
                signed_in(),
                None,
            ),
            case(
                "别的应用下的 Codex OAuth 卡：恒查，按绑定的号",
                AppType::Claude,
                oauth(
                    json!({ "providerType": "codex_oauth", "authBinding": binding("codex_oauth", "acct-2") }),
                ),
                signed_in(),
                Some((account(CODEX, "acct-2"), codex(Some("acct-2")), 5)),
            ),
            case(
                "没绑账号：授权中心的默认账号",
                AppType::Claude,
                oauth(json!({ "providerType": "codex_oauth" })),
                signed_in(),
                Some((account(CODEX, "cx-default"), codex(None), 5)),
            ),
            case(
                "一个账号都没有：卡片照样画，仓库里没有键",
                AppType::Claude,
                oauth(json!({ "providerType": "codex_oauth" })),
                signed_out(),
                Some((None, codex(None), 5)),
            ),
        ]);
    }

    #[test]
    fn xai_account_cards_resolve_to_the_xai_account() {
        let xai = |account_id: Option<&str>| QuotaDisplay::XaiAccount {
            account_id: account_id.map(str::to_string),
        };
        let oauth = |meta: Value| card(THIRD_PARTY, codex_relay(), meta);
        let grok = |meta: Value| card(OFFICIAL, json!({ "config": "" }), meta);
        check(vec![
            case(
                "xAI OAuth 卡在哪个应用下都按 xAI 账号取（#9899）",
                AppType::Codex,
                oauth(
                    json!({ "providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1") }),
                ),
                signed_in(),
                Some((account(XAI, "xai-1"), xai(Some("xai-1")), 5)),
            ),
            case(
                "官方订阅模板也归到账号键，不读所在应用的客户端登录",
                AppType::Claude,
                oauth(
                    json!({ "providerType": "xai_oauth", "usage_script": official_script(true) }),
                ),
                signed_in(),
                Some((account(XAI, "xai-default"), xai(None), 5)),
            ),
            case(
                "这类卡没有用量开关：旧数据里的 enabled=false 不算",
                AppType::Claude,
                oauth(json!({
                    "providerType": "xai_oauth",
                    "authBinding": binding("xai_oauth", "xai-1"),
                    "usage_script": official_script(false),
                })),
                signed_in(),
                Some((account(XAI, "xai-1"), xai(Some("xai-1")), 5)),
            ),
            case(
                "一个账号都没有、开着官方订阅模板：退回脚本路径，按供应商存",
                AppType::Claude,
                oauth(
                    json!({ "providerType": "xai_oauth", "usage_script": official_script(true) }),
                ),
                signed_out(),
                Some((provider_key(AppType::Claude), xai(None), 5)),
            ),
            case(
                "一个账号都没有、也没开脚本：仓库里没有键",
                AppType::Claude,
                oauth(json!({ "providerType": "xai_oauth" })),
                signed_out(),
                Some((None, xai(None), 5)),
            ),
            case(
                "绑了账号的 Grok 官方卡：默认查，间隔默认 5 分钟",
                AppType::GrokBuild,
                grok(json!({ "authBinding": binding("xai_oauth", " user-1 ") })),
                signed_in(),
                Some((account(XAI, "user-1"), xai(Some(" user-1 ")), 5)),
            ),
            case(
                "绑了账号的 Grok 官方卡关掉了",
                AppType::GrokBuild,
                grok(
                    json!({ "authBinding": binding("xai_oauth", "user-1"), "usage_script": official_script(false) }),
                ),
                signed_in(),
                None,
            ),
            case(
                "没绑账号的 Grok 官方卡读 Grok CLI 的登录",
                AppType::GrokBuild,
                grok(json!({ "usage_script": official_script(true) })),
                signed_in(),
                Some((
                    client_login(AppType::GrokBuild),
                    QuotaDisplay::ClientLogin,
                    0,
                )),
            ),
            case(
                "没绑账号也没开官方订阅",
                AppType::GrokBuild,
                grok(json!({})),
                signed_in(),
                None,
            ),
        ]);
    }

    #[test]
    fn claude_cards_use_the_bound_account_or_the_default_login() {
        let official = || json!({ "env": {} });
        let bound = |script: Value| {
            card(
                OFFICIAL,
                official(),
                json!({ "authBinding": binding("claude_official", " acct-1 "), "usage_script": script }),
            )
        };
        let claude = |account_id: &str| QuotaDisplay::ClaudeAccount {
            account_id: account_id.to_string(),
        };
        check(vec![
            case(
                "绑了账号：没存开关也查",
                AppType::Claude,
                bound(Value::Null),
                signed_in(),
                Some((account(CLAUDE, "acct-1"), claude("acct-1"), 5)),
            ),
            case(
                "绑了账号、开着官方订阅模板：仍是账号键，不是客户端登录（#7267）",
                AppType::Claude,
                bound(official_script(true)),
                signed_in(),
                Some((account(CLAUDE, "acct-1"), claude("acct-1"), 5)),
            ),
            case(
                "绑了账号但关掉了",
                AppType::Claude,
                bound(official_script(false)),
                signed_in(),
                None,
            ),
            case(
                "没写 category、也没有自定义地址的卡同样是官方卡",
                AppType::Claude,
                card(
                    None,
                    official(),
                    json!({ "authBinding": binding("claude_official", "acct-1") }),
                ),
                signed_in(),
                Some((account(CLAUDE, "acct-1"), claude("acct-1"), 5)),
            ),
            case(
                "没绑账号：开了官方订阅才查，读默认登录",
                AppType::Claude,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": official_script(true) }),
                ),
                signed_in(),
                Some((client_login(AppType::Claude), QuotaDisplay::ClientLogin, 0)),
            ),
            case(
                "没绑账号、没开",
                AppType::Claude,
                card(OFFICIAL, official(), json!({})),
                signed_in(),
                None,
            ),
            case(
                "官方卡不跑第三方脚本",
                AppType::Claude,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": script(true, "custom") }),
                ),
                signed_in(),
                None,
            ),
            case(
                "Claude Desktop 的官方卡没有官方订阅额度",
                AppType::ClaudeDesktop,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": official_script(true) }),
                ),
                signed_in(),
                None,
            ),
        ]);
    }

    #[test]
    fn google_cards_use_the_agy_account_only_where_agy_can_switch() {
        let official = || json!({ "env": {}, "config": {} });
        let bound = |script: Value| {
            card(
                OFFICIAL,
                official(),
                json!({ "authBinding": binding("agy_oauth", "acct-1"), "usage_script": script }),
            )
        };
        let cannot_switch = QuotaRuntime {
            agy_can_switch: false,
            ..signed_in()
        };
        check(vec![
            case(
                "没存过用量配置的 Antigravity 官方卡默认查：按绑定的号",
                AppType::Agy,
                bound(Value::Null),
                signed_in(),
                Some((
                    account(AGY, "acct-1"),
                    QuotaDisplay::AgyAccount {
                        account_id: "acct-1".into(),
                    },
                    0,
                )),
            ),
            case(
                "没存过用量配置、也没绑号：默认读 agy 当前登录",
                AppType::Agy,
                card(OFFICIAL, official(), json!({})),
                signed_in(),
                Some((client_login(AppType::Agy), QuotaDisplay::ClientLogin, 0)),
            ),
            case(
                "存过用量配置并关掉了：不查",
                AppType::Agy,
                bound(official_script(false)),
                signed_in(),
                None,
            ),
            case(
                "开了官方订阅：按绑定的号",
                AppType::Agy,
                bound(official_script(true)),
                signed_in(),
                Some((
                    account(AGY, "acct-1"),
                    QuotaDisplay::AgyAccount {
                        account_id: "acct-1".into(),
                    },
                    0,
                )),
            ),
            case(
                "不能切号的平台不按账号查，读 agy 当前登录",
                AppType::Agy,
                bound(official_script(true)),
                cannot_switch,
                Some((client_login(AppType::Agy), QuotaDisplay::ClientLogin, 0)),
            ),
            case(
                "没绑账号的官方卡读 agy 当前登录",
                AppType::Agy,
                card(
                    OFFICIAL,
                    official(),
                    json!({ "usage_script": official_script(true) }),
                ),
                signed_in(),
                Some((client_login(AppType::Agy), QuotaDisplay::ClientLogin, 0)),
            ),
            case(
                "写了网关 Key 的卡不是官方卡：按脚本",
                AppType::Agy,
                card(
                    None,
                    json!({ "env": { "GEMINI_API_KEY": "sk", "GOOGLE_GEMINI_BASE_URL": "https://gw.example" } }),
                    json!({ "usage_script": script(true, "balance") }),
                ),
                signed_in(),
                Some((
                    provider_key(AppType::Agy),
                    QuotaDisplay::Script { multi_plan: true },
                    0,
                )),
            ),
            case(
                "Gemini 的 Google 登录卡（没有 Key 和地址）",
                AppType::Gemini,
                card(
                    None,
                    json!({ "env": {} }),
                    json!({ "usage_script": official_script(true) }),
                ),
                signed_in(),
                Some((client_login(AppType::Gemini), QuotaDisplay::ClientLogin, 0)),
            ),
        ]);
    }

    #[test]
    fn managed_login_cards_of_workbuddy_codebuddy_and_kimi() {
        let kimi_official = || json!({ "provider": { "type": "kimi", "oauth": { "storage": "file", "key": "oauth/kimi-code" } } });
        check(vec![
            case(
                "WorkBuddy 官方登录卡",
                AppType::WorkBuddy,
                card(
                    OFFICIAL,
                    json!({}),
                    json!({ "authBinding": binding("workbuddy_account", " wb-1 ") }),
                ),
                signed_in(),
                Some((
                    account(QuotaAccountService::Workbuddy, "wb-1"),
                    QuotaDisplay::Workbuddy {
                        account_id: id("wb-1"),
                    },
                    5,
                )),
            ),
            case(
                "WorkBuddy 自带模型卡没开脚本",
                AppType::WorkBuddy,
                card(None, json!({}), json!({})),
                signed_in(),
                None,
            ),
            case(
                "CodeBuddy 官方登录卡",
                AppType::Codebuddy,
                card(
                    OFFICIAL,
                    json!({}),
                    json!({ "authBinding": binding("codebuddy_oauth", " u1 ") }),
                ),
                signed_in(),
                Some((
                    account(QuotaAccountService::Codebuddy, "u1"),
                    QuotaDisplay::Codebuddy {
                        account_id: id("u1"),
                    },
                    0,
                )),
            ),
            case(
                "CodeBuddy 官方登录卡还没绑账号：照样画，仓库里没有键",
                AppType::Codebuddy,
                card(OFFICIAL, json!({}), json!({})),
                signed_in(),
                Some((None, QuotaDisplay::Codebuddy { account_id: None }, 0)),
            ),
            case(
                "Kimi 官方账号卡：账号就是供应商 id",
                AppType::Kimi,
                card(None, kimi_official(), json!({})),
                signed_in(),
                Some((
                    account(QuotaAccountService::Kimi, "card"),
                    QuotaDisplay::Kimi {
                        account_id: "card".into(),
                    },
                    5,
                )),
            ),
            case(
                "Kimi 的第三方卡按脚本",
                AppType::Kimi,
                card(
                    None,
                    json!({ "provider": { "type": "openai", "base_url": "https://relay.example" } }),
                    json!({ "usage_script": script(true, "balance") }),
                ),
                signed_in(),
                Some((
                    provider_key(AppType::Kimi),
                    QuotaDisplay::Script { multi_plan: true },
                    0,
                )),
            ),
        ]);
    }

    #[test]
    fn third_party_cards_use_their_usage_script() {
        let relay = |script: Value| {
            card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "usage_script": script }),
            )
        };
        let scripted = |multi_plan, minutes| {
            Some((
                provider_key(AppType::Claude),
                QuotaDisplay::Script { multi_plan },
                minutes,
            ))
        };
        check(vec![
            case(
                "余额 / 自定义脚本",
                AppType::Claude,
                relay(script(true, "balance")),
                signed_in(),
                scripted(true, 0),
            ),
            case(
                "带自动查询间隔",
                AppType::Claude,
                relay(
                    json!({ "enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 10 }),
                ),
                signed_in(),
                scripted(true, 10),
            ),
            case(
                "Coding Plan 的档位不按多套餐展开",
                AppType::Claude,
                relay(script(true, TEMPLATE_TOKEN_PLAN)),
                signed_in(),
                scripted(false, 0),
            ),
            case(
                "第三方卡上的官方订阅模板仍走脚本查询，按供应商存",
                AppType::Claude,
                relay(official_script(true)),
                signed_in(),
                scripted(false, 0),
            ),
            case(
                "关掉了",
                AppType::Claude,
                relay(script(false, "balance")),
                signed_in(),
                None,
            ),
            case(
                "没有用量配置",
                AppType::Claude,
                card(THIRD_PARTY, claude_relay(), Value::Null),
                signed_in(),
                None,
            ),
            case(
                "Codex 写了 API Key 的卡",
                AppType::Codex,
                card(
                    THIRD_PARTY,
                    codex_relay(),
                    json!({ "usage_script": script(true, "balance") }),
                ),
                signed_in(),
                Some((
                    provider_key(AppType::Codex),
                    QuotaDisplay::Script { multi_plan: true },
                    0,
                )),
            ),
            case(
                "不在托盘里的应用同样解析",
                AppType::OpenCode,
                card(
                    None,
                    json!({ "npm": "@ai-sdk/openai" }),
                    json!({ "usage_script": script(true, "balance") }),
                ),
                signed_in(),
                Some((
                    provider_key(AppType::OpenCode),
                    QuotaDisplay::Script { multi_plan: true },
                    0,
                )),
            ),
        ]);
    }

    /// #7267：绑了账号的卡只对应那个账号的键。授权中心的默认账号、客户端登录、用量脚本
    /// 怎么变，都不会把它换成别的键。
    #[test]
    fn bound_cards_never_fall_back_to_another_key() {
        let bound_cards = [
            (
                AppType::Codex,
                card(
                    OFFICIAL,
                    json!({ "auth": {}, "config": "" }),
                    json!({ "authBinding": binding("codex_oauth", "bound"), "usage_script": official_script(true) }),
                ),
                CODEX,
            ),
            (
                AppType::Claude,
                card(
                    OFFICIAL,
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("claude_official", "bound"), "usage_script": official_script(true) }),
                ),
                CLAUDE,
            ),
            (
                AppType::GrokBuild,
                card(
                    OFFICIAL,
                    json!({ "config": "" }),
                    json!({ "authBinding": binding("xai_oauth", "bound"), "usage_script": official_script(true) }),
                ),
                XAI,
            ),
            (
                AppType::Agy,
                card(
                    OFFICIAL,
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("agy_oauth", "bound"), "usage_script": official_script(true) }),
                ),
                AGY,
            ),
            (
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    claude_relay(),
                    json!({ "providerType": "github_copilot", "authBinding": binding("github_copilot", "bound") }),
                ),
                COPILOT,
            ),
        ];
        for (app, provider, service) in bound_cards {
            for runtime in [signed_in(), signed_out()] {
                let source = resolve(&app, &provider, &runtime).expect("bound card has a source");
                assert_eq!(source.key, account(service, "bound"), "{app:?}");
            }
        }
    }

    #[test]
    fn only_script_path_sources_are_refreshed_by_the_tray_panel() {
        let minutes = |app: AppType, provider: Provider, runtime: QuotaRuntime| {
            resolve(&app, &provider, &runtime)
                .expect("source")
                .panel_refresh_minutes()
        };
        let relay = |script: Value| {
            card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "usage_script": script }),
            )
        };
        // 脚本额度按卡上存的间隔；没存就是关着
        assert_eq!(
            minutes(
                AppType::Claude,
                relay(
                    json!({ "enabled": true, "language": "javascript", "code": "", "autoQueryInterval": 10 })
                ),
                signed_in()
            ),
            Some(10)
        );
        assert_eq!(
            minutes(AppType::Claude, relay(script(true, "balance")), signed_in()),
            Some(0)
        );
        // Copilot 反代卡没有用量配置：照卡片自己的间隔
        let copilot = || {
            card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "providerType": "github_copilot" }),
            )
        };
        assert_eq!(minutes(AppType::Claude, copilot(), signed_in()), Some(5));
        assert_eq!(minutes(AppType::Claude, copilot(), signed_out()), Some(5));
        // 账号 / 客户端登录的额度由各自的命令查，面板不补查
        let claude = card(
            OFFICIAL,
            json!({ "env": {} }),
            json!({ "authBinding": binding("claude_official", "acct-1") }),
        );
        assert_eq!(minutes(AppType::Claude, claude, signed_in()), None);
    }

    /// 每种卡的定时重查间隔都是具体数值，界面照着用、不另设默认。这张表就是并入前各卡
    /// 的实际间隔（界面当时自己补的默认也算在内）。
    #[test]
    fn every_card_kind_has_a_concrete_auto_query_interval() {
        let minutes = |app: AppType, provider: Provider| {
            resolve(&app, &provider, &signed_in())
                .expect("source")
                .auto_query_minutes
        };
        let relay = |meta: Value| card(THIRD_PARTY, claude_relay(), meta);
        let official = |settings: Value, meta: Value| card(OFFICIAL, settings, meta);
        let with_interval = |template: &str, interval: u64| json!({ "enabled": true, "language": "javascript", "code": "", "templateType": template, "autoQueryInterval": interval });
        let cases: Vec<(&str, AppType, Provider, u64)> = vec![
            (
                "Copilot CLI 官方卡",
                AppType::Copilot,
                official(
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("github_copilot", "gh-1") }),
                ),
                5,
            ),
            (
                "Copilot 反代卡",
                AppType::Claude,
                relay(json!({ "providerType": "github_copilot" })),
                5,
            ),
            (
                "Copilot 反代卡不读卡上存的间隔",
                AppType::Claude,
                relay(json!({ "usage_script": with_interval(TEMPLATE_GITHUB_COPILOT, 30) })),
                5,
            ),
            (
                "Codex OAuth 卡",
                AppType::Claude,
                relay(json!({ "providerType": "codex_oauth" })),
                5,
            ),
            (
                "Codex OAuth 卡不读卡上存的间隔",
                AppType::Claude,
                relay(
                    json!({ "providerType": "codex_oauth", "usage_script": with_interval("custom", 30) }),
                ),
                5,
            ),
            (
                "xAI OAuth 卡",
                AppType::Claude,
                relay(json!({ "providerType": "xai_oauth" })),
                5,
            ),
            (
                "绑了账号的 Codex 官方卡",
                AppType::Codex,
                official(
                    json!({ "auth": {}, "config": "" }),
                    json!({ "authBinding": binding("codex_oauth", "a") }),
                ),
                5,
            ),
            (
                "绑了账号的 Codex 官方卡，存了间隔",
                AppType::Codex,
                official(
                    json!({ "auth": {}, "config": "" }),
                    json!({ "authBinding": binding("codex_oauth", "a"), "usage_script": with_interval(TEMPLATE_OFFICIAL_SUBSCRIPTION, 12) }),
                ),
                12,
            ),
            (
                "绑了账号的 Claude 官方卡",
                AppType::Claude,
                official(
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("claude_official", "a") }),
                ),
                5,
            ),
            (
                "绑了账号的 Grok 官方卡",
                AppType::GrokBuild,
                official(
                    json!({ "config": "" }),
                    json!({ "authBinding": binding("xai_oauth", "a") }),
                ),
                5,
            ),
            (
                "绑了账号的 Antigravity 官方卡：没存间隔就不定时查",
                AppType::Agy,
                official(
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("agy_oauth", "a"), "usage_script": official_script(true) }),
                ),
                0,
            ),
            (
                "客户端登录：没存间隔就不定时查",
                AppType::Claude,
                official(
                    json!({ "env": {} }),
                    json!({ "usage_script": official_script(true) }),
                ),
                0,
            ),
            (
                "客户端登录，存了间隔",
                AppType::Claude,
                official(
                    json!({ "env": {} }),
                    json!({ "usage_script": with_interval(TEMPLATE_OFFICIAL_SUBSCRIPTION, 10) }),
                ),
                10,
            ),
            (
                "WorkBuddy 官方登录卡",
                AppType::WorkBuddy,
                official(
                    json!({}),
                    json!({ "authBinding": binding("workbuddy_account", "wb") }),
                ),
                5,
            ),
            (
                "CodeBuddy 官方登录卡：不定时查",
                AppType::Codebuddy,
                official(
                    json!({}),
                    json!({ "authBinding": binding("codebuddy_oauth", "cb") }),
                ),
                0,
            ),
            (
                "Kimi 官方账号卡",
                AppType::Kimi,
                card(
                    None,
                    json!({ "provider": { "type": "kimi", "oauth": { "storage": "file", "key": "oauth/kimi-code" } } }),
                    json!({}),
                ),
                5,
            ),
            (
                "第三方脚本：没存间隔就不定时查",
                AppType::Claude,
                relay(json!({ "usage_script": script(true, "balance") })),
                0,
            ),
            (
                "第三方脚本，存了间隔",
                AppType::Claude,
                relay(json!({ "usage_script": with_interval("balance", 30) })),
                30,
            ),
        ];
        for (name, app, provider, expected) in cases {
            assert_eq!(minutes(app, provider), expected, "{name}");
        }
    }

    /// 用量配置弹窗的「测试」查的来源：把额度查询打开之后这张卡会查的那份，和卡片保存
    /// 之后的来源是同一条规则算出来的。
    #[test]
    fn test_source_is_what_the_card_would_query_once_enabled() {
        let test_source = |app: AppType, provider: Provider, runtime: QuotaRuntime| {
            resolve_as_enabled(&app, &provider, &runtime).map(|source| (source.key, source.display))
        };
        let official = |settings: Value, meta: Value| card(OFFICIAL, settings, meta);

        // 没开额度查询的官方卡：卡片不查，测试查客户端自己的登录
        let claude = official(json!({ "env": {} }), json!({}));
        assert_eq!(resolve(&AppType::Claude, &claude, &signed_in()), None);
        assert_eq!(
            test_source(AppType::Claude, claude, signed_in()),
            Some((client_login(AppType::Claude), QuotaDisplay::ClientLogin))
        );
        // 绑了号、关掉了的 Antigravity 官方卡：按那个号查，不读 agy 当前登录
        let agy = official(
            json!({ "env": {} }),
            json!({ "authBinding": binding("agy_oauth", "acct-1"), "usage_script": official_script(false) }),
        );
        assert_eq!(resolve(&AppType::Agy, &agy, &signed_in()), None);
        assert_eq!(
            test_source(AppType::Agy, agy, signed_in()),
            Some((
                account(AGY, "acct-1"),
                QuotaDisplay::AgyAccount {
                    account_id: "acct-1".into()
                }
            ))
        );
        // 绑了号、关掉了的 Codex 官方卡：测试照样按绑定的号
        let codex = official(
            json!({ "auth": {}, "config": "" }),
            json!({ "authBinding": binding("codex_oauth", "acct-1"), "usage_script": official_script(false) }),
        );
        assert_eq!(resolve(&AppType::Codex, &codex, &signed_in()), None);
        assert_eq!(
            test_source(AppType::Codex, codex, signed_in()),
            Some((
                account(CODEX, "acct-1"),
                QuotaDisplay::CodexAccount {
                    account_id: id("acct-1")
                }
            ))
        );
        // 没绑号、没开的 Copilot CLI 官方卡：跟 CLI 当前登录；CLI 没登录时定不出账号
        let copilot_cli = || official(json!({ "env": { "COPILOT_MODEL": "gpt-5" } }), json!({}));
        assert_eq!(
            test_source(AppType::Copilot, copilot_cli(), signed_in()),
            Some((
                account(COPILOT, "gh-cli"),
                QuotaDisplay::CopilotCli {
                    account_id: id("gh-cli"),
                    cli_login: None
                }
            ))
        );
        assert_eq!(
            test_source(AppType::Copilot, copilot_cli(), signed_out()),
            Some((
                None,
                QuotaDisplay::CopilotCli {
                    account_id: None,
                    cli_login: None
                }
            ))
        );
        // 第三方卡：「测试」拿表单里的值试查，不属于哪个来源
        let relay = |meta: Value| card(THIRD_PARTY, claude_relay(), meta);
        assert_eq!(
            test_source(
                AppType::Claude,
                relay(json!({ "usage_script": script(true, "balance") })),
                signed_in()
            ),
            None
        );
        assert_eq!(
            test_source(AppType::Claude, relay(json!({})), signed_in()),
            None
        );
        // 卡上存着官方订阅模板的第三方卡：直接查这个应用的客户端登录，不看卡上存的开关
        for enabled in [false, true] {
            assert_eq!(
                test_source(
                    AppType::Claude,
                    relay(json!({ "usage_script": official_script(enabled) })),
                    signed_in()
                ),
                Some((client_login(AppType::Claude), QuotaDisplay::ClientLogin)),
                "enabled={enabled}"
            );
        }
        // 没改卡上存的开关
        let saved = relay(json!({ "usage_script": official_script(false) }));
        let _ = resolve_as_enabled(&AppType::Claude, &saved, &signed_in());
        assert_eq!(resolve(&AppType::Claude, &saved, &signed_in()), None);
    }

    /// 类型或绑定已经是别的、用量模板还留着 Copilot 的旧卡：额度仍按 Copilot 反代卡恒查
    /// GitHub 账号的（#10106），不看用量开关，也不换成副标题写的那种账号。
    #[test]
    fn stale_copilot_template_still_resolves_to_the_copilot_quota() {
        let stale = || script(false, TEMPLATE_GITHUB_COPILOT);
        let codebuddy = crate::codebuddy_config::OFFICIAL_AUTH_PROVIDER;
        let cards = vec![
            (
                "Codex OAuth 卡",
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    claude_relay(),
                    json!({ "providerType": "codex_oauth", "authBinding": binding("codex_oauth", "cx-1"), "usage_script": stale() }),
                ),
            ),
            (
                "xAI OAuth 卡",
                AppType::Claude,
                card(
                    THIRD_PARTY,
                    claude_relay(),
                    json!({ "providerType": "xai_oauth", "authBinding": binding("xai_oauth", "xai-1"), "usage_script": stale() }),
                ),
            ),
            (
                "绑了号的 Codex 官方卡",
                AppType::Codex,
                card(
                    OFFICIAL,
                    json!({ "auth": {}, "config": "" }),
                    json!({ "authBinding": binding("codex_oauth", "cx-1"), "usage_script": stale() }),
                ),
            ),
            (
                "绑了号的 Claude 官方卡",
                AppType::Claude,
                card(
                    OFFICIAL,
                    json!({ "env": {} }),
                    json!({ "authBinding": binding("claude_official", "acct-1"), "usage_script": stale() }),
                ),
            ),
            (
                "绑了号的 Grok 官方卡",
                AppType::GrokBuild,
                card(
                    OFFICIAL,
                    json!({ "config": "" }),
                    json!({ "authBinding": binding("xai_oauth", "user-1"), "usage_script": stale() }),
                ),
            ),
            (
                "WorkBuddy 官方登录卡",
                AppType::WorkBuddy,
                card(
                    OFFICIAL,
                    json!({}),
                    json!({ "authBinding": binding("workbuddy_account", "wb-1"), "usage_script": stale() }),
                ),
            ),
            (
                "CodeBuddy 官方登录卡",
                AppType::Codebuddy,
                card(
                    OFFICIAL,
                    json!({}),
                    json!({ "authBinding": binding(codebuddy, "u1"), "usage_script": stale() }),
                ),
            ),
        ];
        for (name, app, provider) in cards {
            let source = resolve(&app, &provider, &signed_in()).expect(name);
            assert_eq!(source.key, account(COPILOT, "gh-default"), "{name}");
            assert_eq!(
                source.display,
                QuotaDisplay::Copilot { account_id: None },
                "{name}"
            );
            assert_eq!(source.auto_query_minutes, 5, "{name}");
            // 授权中心里没有 GitHub 账号：仍走 Copilot 查询路径，结果按供应商存
            let signed_out_source = resolve(&app, &provider, &signed_out()).expect(name);
            assert_eq!(signed_out_source.key, provider_key(app.clone()), "{name}");
            assert_eq!(
                signed_out_source.display,
                QuotaDisplay::Copilot { account_id: None },
                "{name}"
            );
        }
    }

    /// 只按旧地址认出的 Copilot 卡不按反代卡画，但开着的用量脚本查的仍是 Copilot 额度
    /// （官方接口，受「只手动查询额度」约束），指定的是卡上绑的 GitHub 账号。
    #[test]
    fn legacy_url_copilot_card_keeps_querying_copilot_through_the_script_path() {
        let legacy = card(
            THIRD_PARTY,
            json!({ "env": { "ANTHROPIC_BASE_URL": "https://api.githubcopilot.com" } }),
            json!({ "githubAccountId": "gh-old", "usage_script": script(true, "custom") }),
        );
        let source = resolve(&AppType::Claude, &legacy, &signed_in()).expect("script source");
        assert_eq!(source.key, provider_key(AppType::Claude));
        assert_eq!(source.display, QuotaDisplay::Script { multi_plan: true });
        assert!(source.queries_official_api());
        assert_eq!(source.script_copilot_account(), Some("gh-old"));
    }

    #[test]
    fn source_serializes_for_the_provider_card() {
        let source = resolve(
            &AppType::Codex,
            &card(
                OFFICIAL,
                json!({ "auth": {}, "config": "" }),
                json!({ "authBinding": binding("codex_oauth", "acct-1") }),
            ),
            &signed_in(),
        );
        assert_eq!(
            serde_json::to_value(&source).expect("serialize source"),
            json!({
                "key": { "kind": "account", "service": "codex", "accountId": "acct-1" },
                "display": { "kind": "codexAccount", "accountId": "acct-1" },
                "autoQueryMinutes": 5,
            })
        );

        let script = resolve(
            &AppType::Claude,
            &card(
                THIRD_PARTY,
                claude_relay(),
                json!({ "usage_script": script(true, "balance") }),
            ),
            &signed_in(),
        );
        assert_eq!(
            serde_json::to_value(&script).expect("serialize source"),
            json!({
                "key": { "kind": "provider", "app": "claude", "providerId": "card" },
                "display": { "kind": "script", "multiPlan": true },
                "autoQueryMinutes": 0,
            })
        );
        assert_eq!(
            serde_json::to_value(QuotaDisplay::ClientLogin).expect("serialize display"),
            json!({ "kind": "clientLogin" })
        );
        assert_eq!(
            serde_json::to_value(QuotaDisplay::CopilotCli {
                account_id: None,
                cli_login: Some("octo".into()),
            })
            .expect("serialize display"),
            json!({ "kind": "copilotCli", "accountId": null, "cliLogin": "octo" })
        );
        assert_eq!(
            serde_json::to_value(QuotaDisplay::Workbuddy {
                account_id: Some("wb-1".into()),
            })
            .expect("serialize display"),
            json!({ "kind": "workbuddy", "accountId": "wb-1" })
        );
    }
}
