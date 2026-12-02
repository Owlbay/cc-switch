//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（进程内、写穿式）。
//!
//! 各额度查询命令、托盘悬停、托盘面板都经统一刷新入口（[`refresh`]）取数，结果由它写入；
//! 系统托盘构建菜单时读取。不持久化，进程重启即空，由下一次自动查询或托盘悬停触发的刷新
//! 重新填充。例外只有 Antigravity、WorkBuddy 账号表里落盘的“上一次额度”（只有当前登着的
//! 号能实时查）：那份是备份，仓库里没有这个键的数据时由 [`last_known`] 装回来，别处不直接
//! 读——`tests::persisted_quota_is_loaded_only_into_the_store` 守着。
//!
//! 快照画成什么（档位、百分比、重置时间、余额、失败原因）只在 `view` 里解释一遍，给出与
//! 语言无关的 [`QuotaPresentation`]（[`view_for_card`] / [`view_for_key`]）；托盘和别的
//! 展示面只把它写成文字。
//!
//! 什么时候真的去查（「只手动查询额度」、复用窗口、强制刷新）只在刷新入口决定，仓库也只有
//! 它写：`tests::quota_is_written_only_through_refresh` 守着这条边界。
//!
//! 额度快照只放在这里：`tests::quota_snapshots_stay_in_quota_store` 会在别的文件自己
//! 攒一份额度缓存时让构建失败。
//!
//! 账号被删除 / 登出、卡片关掉或删掉额度查询、客户端换了登录的号之后，对应快照经
//! [`forget_account`]、[`forget_service_accounts`]、[`forget_unused`]、
//! [`forget_client_login`] 立即清除。
//!
//! “这张卡的额度属于谁”也只在这里解析（[`resolve`]）：托盘、脚本查询的写仓库处、供应商卡片
//! 用的是同一份结果，`tests::quota_source_is_resolved_only_here` 守着这条边界。

mod copilot;
mod failure;
mod fetch;
mod forget;
mod key;
mod refresh;
mod source;
mod store;
mod view;

#[cfg(test)]
pub(crate) use copilot::tests::usage as copilot_usage_fixture;
pub use copilot::CopilotQuota;
#[cfg(test)]
pub(crate) use copilot::COPILOT_UNIT_PREMIUM;
#[cfg(test)]
pub(crate) use failure::KEEP_LAST_GOOD_MS;
pub use failure::{classify, QuotaFailureKind, QuotaFetchError};
pub(crate) use fetch::fetch_copilot;
#[cfg(test)]
pub(crate) use fetch::workbuddy_quota_with;
pub use forget::{forget_account, forget_client_login, forget_service_accounts, forget_unused};
pub use key::{QuotaAccountService, QuotaSourceKey};
#[cfg(test)]
pub(crate) use refresh::last_known_with;
pub use refresh::{
    last_known, read, refresh, refresh_interactive, refresh_view, tray_max_age, QuotaRequest,
    QuotaTrigger, Refreshed, TRAY_HOVER_MAX_AGE,
};
pub use source::{
    resolve, resolve_as_enabled, resolve_identified, QuotaDisplay, QuotaRuntime, QuotaSource,
    QuotaSourceSummary,
};
pub use store::{QuotaEntrySummary, QuotaRaw, QuotaShape, QuotaStore};
#[cfg(test)]
pub(crate) use tests::production_part;
#[allow(unused_imports)]
pub use view::view_for_card;
#[cfg(test)]
pub(crate) use view::QuotaViewFailure;
pub use view::{
    is_almost_out, view_for_key, worst_left, CopilotItem, QuotaLineSubject, QuotaLineValue,
    QuotaPresentation, QuotaViewLine, QuotaViewStatus, TierGroup, WARN_BELOW_PERCENT,
};

#[cfg(test)]
mod tests {
    /// 允许直接持有额度快照 map 的目录：只有本模块。
    const OWNER_DIR: &str = "services/quota";
    /// `AppState` 是仓库唯一的持有者，只有它可以新建。
    const STORE_HOLDER: &str = "store.rs";
    const FORBIDDEN_CONSTRUCTION: &[&str] = &["QuotaStore::new(", "QuotaStore::default("];
    const FORBIDDEN_CACHE_TYPES: &[&str] = &[
        "struct UsageCache",
        "UsageCache::",
        "UsageCache>",
        "&UsageCache",
    ];
    const MAP_TYPES: &[&str] = &["HashMap<", "BTreeMap<", "DashMap<"];
    const QUOTA_VALUES: &[&str] = &[
        "SubscriptionQuota>",
        "UsageResult>",
        "CopilotQuota>",
        "CopilotUsageResponse>",
        "QuotaEntry>",
        "QuotaRaw>",
        "CodebuddyQuota>",
        "WorkBuddyQuota>",
    ];

    const CFG_TEST: &str = "#[cfg(test)]";
    /// 花括号各只写这一处：本文件自己也要过这个扫描，字面量里的花括号得成对。
    const OPEN_BRACE: u8 = b'{';
    const CLOSE_BRACE: u8 = b'}';

    /// 生产代码：把每个 `#[cfg(test)]` 和紧跟着的那一项（`mod … { … }`、函数、`use …;`、
    /// 结构体字段、枚举成员）抹成空白，其余原样留着——文件中间有一段测试代码，后面的生产
    /// 代码照样要查。换行保留，行号对得上原文件。
    pub(crate) fn production_part(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = String::with_capacity(source.len());
        let mut kept_from = 0;
        let mut search_from = 0;
        while let Some(found) = source[search_from..].find(CFG_TEST) {
            let start = search_from + found;
            // 这一项到哪里结束：先遇到 `;` 就到它，先遇到 `{` 就到配对的 `}`。挂在字段、
            // 成员、参数上的到这一项后面的 `,`；后面没有逗号（最后一项）时到外层的右括号
            // 为止，那个括号是外层的，留着。圆括号、方括号、尖括号里的逗号不算这一项的结束。
            let mut braces = 0usize;
            let mut nested = 0usize;
            let mut end = bytes.len();
            let item = start + CFG_TEST.len();
            for (offset, byte) in bytes[item..].iter().copied().enumerate() {
                let at = item + offset;
                let top = braces == 0 && nested == 0;
                if byte == OPEN_BRACE {
                    braces += 1;
                } else if byte == CLOSE_BRACE && braces > 0 {
                    braces -= 1;
                    if braces == 0 && nested == 0 {
                        end = at + 1;
                        break;
                    }
                } else if top && (byte == CLOSE_BRACE || byte == b')' || byte == b']') {
                    end = at;
                    break;
                } else if top && (byte == b';' || byte == b',') {
                    end = at + 1;
                    break;
                } else if braces == 0 && matches!(byte, b'(' | b'[' | b'<') {
                    nested += 1;
                } else if braces == 0 && nested > 0 && matches!(byte, b')' | b']' | b'>') {
                    // `->`、`=>` 里的 `>` 不是括号
                    if byte != b'>' || !matches!(bytes[at - 1], b'-' | b'=') {
                        nested -= 1;
                    }
                }
            }
            out.push_str(&source[kept_from..start]);
            out.extend(source[start..end].chars().filter(|c| *c == '\n'));
            kept_from = end;
            search_from = end;
        }
        out.push_str(&source[kept_from..]);
        out
    }

    #[test]
    fn production_part_drops_only_the_test_items() {
        let source = "fn a() {}\n\
            #[cfg(test)]\nmod tests {\n    fn t() { let _ = QuotaStore::new(); }\n}\n\
            fn b() {}\n\
            #[cfg(test)]\nuse helper::seed;\n\
            #[cfg(test)]\npub fn seed(&self) {\n    self.put(1);\n}\n\
            fn c() {}\n";
        let production = production_part(source);
        for kept in ["fn a() {}", "fn b() {}", "fn c() {}"] {
            assert!(production.contains(kept), "{kept}");
        }
        for dropped in ["QuotaStore::new", "helper::seed", "self.put", "cfg(test)"] {
            assert!(!production.contains(dropped), "{dropped}");
        }
        assert_eq!(
            production.lines().count(),
            source.lines().count(),
            "行号不变"
        );
        assert_eq!(
            production.lines().position(|line| line == "fn c() {}"),
            source.lines().position(|line| line == "fn c() {}")
        );
    }

    /// `#[cfg(test)]` 挂在结构体字段、枚举成员上：只抹这一项（到它后面的逗号，或者外层的
    /// 右括号之前），后面的字段、整个文件余下的生产代码都要留着接着查。
    #[test]
    fn production_part_drops_only_the_field_under_cfg_test() {
        let source = "struct Manager {\n\
            \x20   client: Client,\n\
            \x20   #[cfg(test)]\n\
            \x20   overrides: Mutex<HashMap<String, (u8, u8)>>,\n\
            \x20   cache: RwLock<HashMap<String, SubscriptionQuota>>,\n\
            \x20   #[cfg(test)]\n\
            \x20   last: Option<TestProbe>\n\
            }\n\
            enum Mode {\n\
            \x20   Live,\n\
            \x20   #[cfg(test)]\n\
            \x20   Fake { reply: String },\n\
            \x20   Offline,\n\
            }\n\
            fn build(a: u8, #[cfg(test)] probe: TestProbe) -> u8 { a }\n\
            fn later() { let _ = QuotaStore::new(); }\n";
        let production = production_part(source);
        for kept in [
            "client: Client,",
            "cache: RwLock<HashMap<String, SubscriptionQuota>>,",
            "Live,",
            "Offline,",
            "fn build(a: u8, ) -> u8 { a }",
            "fn later() { let _ = QuotaStore::new(); }",
        ] {
            assert!(production.contains(kept), "{kept}\n{production}");
        }
        for dropped in ["overrides", "TestProbe", "Fake", "cfg(test)"] {
            assert!(!production.contains(dropped), "{dropped}\n{production}");
        }
        assert_eq!(
            production.matches('{').count(),
            production.matches('}').count()
        );
        assert_eq!(production.lines().count(), source.lines().count());
        // 字段后面的生产代码里藏着的私有额度缓存照样查得到
        assert!(production
            .lines()
            .any(|line| violation(line, false).is_some()));
    }

    fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read src dir") {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    fn violation(line: &str, may_construct: bool) -> Option<String> {
        if let Some(pattern) = FORBIDDEN_CACHE_TYPES.iter().find(|p| line.contains(*p)) {
            return Some((*pattern).to_string());
        }
        if !may_construct {
            if let Some(pattern) = FORBIDDEN_CONSTRUCTION.iter().find(|p| line.contains(*p)) {
                return Some((*pattern).to_string());
            }
        }
        let map = MAP_TYPES.iter().find(|p| line.contains(*p))?;
        let value = QUOTA_VALUES.iter().find(|p| line.contains(*p))?;
        Some(format!("{map}..{value}"))
    }

    #[test]
    fn violation_patterns_catch_a_private_quota_cache() {
        let caught = [
            "    codex_oauth: RwLock<HashMap<String, SubscriptionQuota>>,",
            "static CACHE: Mutex<HashMap<(AppType, String), UsageResult>> = todo!();",
            "    usage_cache: &UsageCache,",
            "let store = QuotaStore::new();",
        ];
        for line in caught {
            assert!(violation(line, false).is_some(), "{line}");
        }
        let allowed = [
            "// 经 useUsageCacheBridge 盲写回 query 缓存",
            "    quota_store: &QuotaStore,",
            "static QUERIES: Mutex<HashMap<(AppType, String), Instant>> = todo!();",
            ") -> Result<SubscriptionQuota, String> {",
        ];
        for line in allowed {
            assert_eq!(violation(line, false), None, "{line}");
        }
        assert_eq!(
            violation("quota_store: Arc::new(QuotaStore::new()),", true),
            None
        );
    }

    /// 别的文件不能自己判断额度来源：这些写法只在按用量开关、模板、绑定账号推来源时才出现。
    const FORBIDDEN_SOURCE_RULES: &[&str] = &[
        "TrayUsageSource",
        "tray_usage_source",
        "provider_uses_official_subscription",
        "queries_official_account",
        "has_usage_script_enabled",
    ];
    /// 托盘另外不能自己拼账号键、读用量开关和间隔、认官方订阅模板：都从 `quota::resolve` 拿。
    const FORBIDDEN_IN_TRAY: &[&str] = &[
        "QuotaSourceKey::account(",
        ".auto_query_interval",
        "\"official_subscription\"",
        "script.enabled",
    ];
    const TRAY: &str = "tray.rs";

    fn source_rule_violation(line: &str, in_tray: bool) -> Option<&'static str> {
        let tray_only = if in_tray { FORBIDDEN_IN_TRAY } else { &[] };
        FORBIDDEN_SOURCE_RULES
            .iter()
            .chain(tray_only)
            .find(|pattern| line.contains(*pattern))
            .copied()
    }

    #[test]
    fn source_rule_patterns_catch_a_private_source_decision() {
        let caught = [
            "enum TrayUsageSource {",
            "fn tray_usage_source(app_type: &AppType, provider: &Provider) -> Option<Source> {",
            "    if provider.has_usage_script_enabled() {",
        ];
        for line in caught {
            assert!(source_rule_violation(line, false).is_some(), "{line}");
        }
        let tray_only = [
            "let key = QuotaSourceKey::account(QuotaAccountService::Codex, id);",
            "script.template_type.as_deref() == Some(\"official_subscription\")",
            "        .map(|script| script.enabled)",
            "        .and_then(|script| script.auto_query_interval)",
        ];
        for line in tray_only {
            assert!(source_rule_violation(line, true).is_some(), "{line}");
            assert_eq!(source_rule_violation(line, false), None, "{line}");
        }
        let allowed = [
            "let key = tray_usage_key(app_type, provider, runtime);",
            "    pub auto_query_interval: Option<u64>,",
            "quota_store.invalidate(&QuotaSourceKey::client_login(app_type.clone()));",
            "    // commands::provider 的 token_plan / official_subscription 分支把每档扁平化成一条",
        ];
        for line in allowed {
            assert_eq!(source_rule_violation(line, true), None, "{line}");
        }
    }

    #[test]
    fn quota_source_is_resolved_only_here() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let tray = src.join(TRAY);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            if path.starts_with(&owner_dir) || path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            for (index, line) in production_part(&source).lines().enumerate() {
                if let Some(pattern) = source_rule_violation(line, path == tray) {
                    let relative = path.strip_prefix(&src).unwrap_or(&path);
                    violations.push(format!(
                        "src/{}:{}: `{pattern}`",
                        relative.display(),
                        index + 1
                    ));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "quota source decided outside src/{OWNER_DIR}:\n  {}\n\
             Ask services::quota::resolve(app, provider, &QuotaRuntime) which key a card's \
             quota lives under (and QuotaSource::queries_official_api for the manual-only \
             policy); do not re-derive it from usage_script, templates or account bindings.",
            violations.join("\n  ")
        );
    }

    /// 写仓库的调用：只有刷新入口可以有。
    const STORE_WRITES: &[&str] = &[
        ".put(",
        ".put_error(",
        ".put_at(",
        ".put_error_at(",
        ".restore(",
    ];
    /// 仓库在别处的名字：`AppState.quota_store`。
    const STORE_FIELD: &str = "quota_store";
    const REFRESH_ENTRY: &str = "refresh.rs";
    const STORE_FILE: &str = "store.rs";

    /// 去掉空白后找“对额度仓库的写入”：`quota_store` 后面直接跟着写入方法（链式调用常被
    /// rustfmt 折成几行）。
    fn store_write(source: &str) -> Option<String> {
        let compact: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        STORE_WRITES
            .iter()
            .map(|write| format!("{STORE_FIELD}{write}"))
            .find(|pattern| compact.contains(pattern.as_str()))
    }

    #[test]
    fn store_write_patterns_catch_a_direct_put() {
        let caught = [
            "app_state.quota_store.put(key, quota.clone());",
            "state\n    .quota_store\n    .put(\n        key,\n        raw,\n    );",
            "state.quota_store.put_error(key, &message);",
            "state.quota_store.restore(key, persisted);",
        ];
        for source in caught {
            assert!(store_write(source).is_some(), "{source}");
        }
        let allowed = [
            "quota::refresh(app, key, max_age, QuotaTrigger::Auto).await",
            "quota::read(&app_state.quota_store, &key)",
            "app_state.quota_store.invalidate_all();",
            "state.quota_store.snapshot()",
        ];
        for source in allowed {
            assert_eq!(store_write(source), None, "{source}");
        }
    }

    /// 写入只经统一刷新入口：别的文件不直接写额度仓库（`put` 本来也只在本模块内可见，
    /// 这里再按源码守一道，连同模块内部——只有 `refresh.rs` 调写入方法）。
    #[test]
    fn quota_is_written_only_through_refresh() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            if path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            let production = production_part(&source);
            let production = production.as_str();
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .display()
                .to_string();
            if !path.starts_with(&owner_dir) {
                if let Some(pattern) = store_write(production) {
                    violations.push(format!("src/{relative}: `{pattern}`"));
                }
                continue;
            }
            // 模块内部：仓库本体定义写入方法，刷新入口调用它们，其余文件都不写
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name == REFRESH_ENTRY || name == STORE_FILE {
                continue;
            }
            if let Some(write) = STORE_WRITES.iter().find(|w| production.contains(**w)) {
                violations.push(format!("src/{relative}: `{write}`"));
            }
        }

        assert!(
            violations.is_empty(),
            "quota store written outside the refresh entry:\n  {}\n\
             Fetch through services::quota::refresh(app, key, max_age, trigger) (or \
             refresh_interactive for a command); it applies the manual-only policy and the \
             reuse window, writes the store, emits usage-cache-updated and refreshes the tray. \
             Do not put results into AppState.quota_store yourself.",
            violations.join("\n  ")
        );
    }

    /// 经统一刷新入口取数的额度命令：函数体里必须调 `quota::refresh` / `refresh_interactive`。
    const QUOTA_FETCH_COMMANDS: &[&str] = &[
        "get_subscription_quota",
        "get_codex_oauth_quota",
        "get_xai_oauth_quota",
        "get_claude_account_quota",
        "agy_account_quota",
        "kimi_oauth_quota",
        "codebuddy_account_quota",
        "workbuddy_account_quota",
        "copilot_get_usage",
        "copilot_get_usage_for_account",
        "queryProviderUsage",
        "get_quota_view",
    ];
    /// 名字里带 quota / usage / balance、但不经刷新入口的命令，各有原因。
    const NOT_THROUGH_REFRESH: &[(&str, &str)] = &[
        (
            "agy_account_last_quota",
            "只读仓库里这个号上一次的结果（quota::last_known），不取数",
        ),
        ("quota_store_snapshot", "诊断：只读仓库的摘要和来源解析"),
        (
            "get_balance",
            "用量配置弹窗的「测试」：拿表单里还没保存的地址和 Key 试查，不属于哪张卡",
        ),
        ("get_coding_plan_quota", "同 get_balance，试查 Coding Plan"),
        (
            "testUsageScript",
            "用量配置弹窗的「测试」：试跑还没保存的脚本，不落仓库",
        ),
        ("update_pi_provider_usage_script", "保存用量配置，不取数"),
        ("get_usage_summary", "用量统计（本地会话日志），不是额度"),
        ("get_usage_summary_by_app", "用量统计，不是额度"),
        ("get_usage_trends", "用量统计，不是额度"),
        ("get_usage_first_date", "用量统计，不是额度"),
        ("get_session_usage_summary", "用量统计，不是额度"),
        ("get_session_usage_last_sync", "用量统计，不是额度"),
        ("sync_session_usage", "用量统计，不是额度"),
        ("rebuild_codex_usage", "用量统计，不是额度"),
        ("get_codex_sessions_disk_usage", "磁盘占用，不是额度"),
    ];
    const QUOTA_COMMAND_WORDS: &[&str] = &["quota", "usage", "balance"];
    const REFRESH_CALLS: &[&str] = &[
        "quota::refresh(",
        "quota::refresh_interactive(",
        // 刷新之后顺手读出展示模型（`refresh.rs`，里面调的就是 `refresh_interactive`）
        "quota::refresh_view(",
    ];

    /// `lib.rs` 里 `generate_handler![…]` 注册的命令名（路径的最后一段）。
    fn registered_commands(lib: &str) -> Vec<String> {
        let list = lib
            .split("generate_handler![")
            .nth(1)
            .and_then(|rest| rest.split("])").next())
            .expect("generate_handler! list in lib.rs");
        list.lines()
            .map(|line| line.split("//").next().unwrap_or_default().trim())
            .flat_map(|line| line.split(','))
            .filter_map(|path| path.trim().rsplit("::").next())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// `fn name(` 的函数体（到配对的右花括号为止）；找不到返回 `None`。
    fn function_body<'a>(source: &'a str, name: &str) -> Option<&'a str> {
        let start = source.find(&format!("fn {name}("))?;
        let open = start + source[start..].find(OPEN_BRACE as char)?;
        let mut depth = 0usize;
        for (offset, byte) in source.as_bytes()[open..].iter().copied().enumerate() {
            if byte == OPEN_BRACE {
                depth += 1;
            } else if byte == CLOSE_BRACE {
                depth -= 1;
                if depth == 0 {
                    return Some(&source[open..=open + offset]);
                }
            }
        }
        None
    }

    #[test]
    fn command_scanners_read_names_and_bodies() {
        let lib = "x.invoke_handler(tauri::generate_handler![\n\
            commands::get_providers,\n\
            // commands::old_one,\n\
            commands::queryProviderUsage, commands::quota_store_snapshot,\n\
            crate::other::path::get_balance,\n\
            ])\n.run(commands::not_a_command)";
        assert_eq!(
            registered_commands(lib),
            [
                "get_providers",
                "queryProviderUsage",
                "quota_store_snapshot",
                "get_balance"
            ]
        );
        let source =
            "pub async fn a_quota(app: X) -> R {\n    if x { quota::refresh(a).await }\n}\n\
            pub fn b_quota() -> R { direct() }\n";
        assert!(function_body(source, "a_quota")
            .unwrap()
            .contains("quota::refresh("));
        assert_eq!(function_body(source, "b_quota"), Some("{ direct() }"));
        assert_eq!(function_body(source, "quota"), None);
    }

    /// 注册给界面的额度命令都经统一刷新入口：名单里的命令函数体必须调刷新入口；名字里带
    /// quota / usage / balance 的已注册命令必须在名单或例外表里表态。新加一个直接调取数
    /// 函数的额度命令（绕开「只手动查询额度」、复用窗口、写仓库）过不了这里。
    #[test]
    fn registered_quota_commands_fetch_through_refresh() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let lib = std::fs::read_to_string(src.join("lib.rs")).expect("read lib.rs");
        let registered = registered_commands(&lib);
        let mut files = Vec::new();
        rust_files(&src.join("commands"), &mut files);
        let sources: Vec<String> = files
            .iter()
            .map(|path| production_part(&std::fs::read_to_string(path).expect("read source")))
            .collect();
        let exempt = |name: &str| {
            NOT_THROUGH_REFRESH
                .iter()
                .any(|(exempt, _)| *exempt == name)
        };

        let mut problems = Vec::new();
        for name in QUOTA_FETCH_COMMANDS {
            if exempt(name) {
                problems.push(format!("`{name}` is in both lists"));
            }
            if !registered.iter().any(|registered| registered == name) {
                problems.push(format!("`{name}` is not registered in lib.rs"));
            }
            match sources
                .iter()
                .find_map(|source| function_body(source, name))
            {
                None => problems.push(format!("`{name}` not found under src/commands")),
                Some(body) if !REFRESH_CALLS.iter().any(|call| body.contains(call)) => problems
                    .push(format!(
                        "`{name}` does not call quota::refresh / quota::refresh_interactive"
                    )),
                Some(_) => {}
            }
        }
        for (name, reason) in NOT_THROUGH_REFRESH {
            if reason.trim().is_empty() {
                problems.push(format!("`{name}` is exempt without a reason"));
            }
            if !registered.iter().any(|registered| registered == name) {
                problems.push(format!("`{name}` is exempt but no longer registered"));
            }
        }
        for name in &registered {
            let lower = name.to_lowercase();
            let quota_like = QUOTA_COMMAND_WORDS.iter().any(|word| lower.contains(word));
            if quota_like && !QUOTA_FETCH_COMMANDS.contains(&name.as_str()) && !exempt(name) {
                problems.push(format!(
                    "`{name}` looks like a quota command but is in neither list"
                ));
            }
        }

        assert!(
            problems.is_empty(),
            "quota commands and the refresh entry disagree:\n  {}\n\
             A command that fetches quota must go through services::quota::refresh_interactive \
             (add it to QUOTA_FETCH_COMMANDS). One that does not fetch, or fetches something \
             that is not a card's quota, goes into NOT_THROUGH_REFRESH with its reason.",
            problems.join("\n  ")
        );
    }

    /// Antigravity、WorkBuddy 的账号表里各落盘着每个号上一次查到的额度。那份只是备份：
    /// 读它的只有 `fetch.rs` 的 `load_persisted`（给仓库装回数据），写它的只有各自取数成功
    /// 的那一处。账号服务自己的目录里同样只有访问器本身和那一处写入可以碰它——取数函数
    /// 自己去读盘（不经仓库）也过不了。
    struct PersistedQuota {
        /// 账号服务的目录（相对 `src/`），里面每个文件都查
        owner: &'static str,
        /// 账号表里存额度的字段的写法
        field: &'static str,
        /// 字段所在的文件；只有它里面的写入方法和访问器可以碰字段
        store_file: &'static str,
        /// 落盘的方法，和唯一可以调它的 (文件, 函数)
        write: &'static str,
        writer: (&'static str, &'static str),
    }
    const PERSISTED: &[PersistedQuota] = &[
        PersistedQuota {
            owner: "services/agy_account/",
            field: ".last_quota",
            store_file: "services/agy_account/mod.rs",
            write: "record_quota",
            writer: ("commands/agy_account.rs", "fetch_agy_quota"),
        },
        PersistedQuota {
            owner: "services/workbuddy_account/",
            field: ".quota",
            store_file: "services/workbuddy_account/mod.rs",
            write: "save_quota",
            writer: ("services/workbuddy_account/quota.rs", "account_quota"),
        },
    ];
    /// 读落盘额度的访问器（各账号服务都叫这个名字）。除了它自己的函数体（WorkBuddy 的
    /// 异步外壳调同名的方法），只有装回仓库的那个函数可以调。
    const PERSISTED_READ: &str = "persisted_quota";
    const PERSISTED_LOADER: (&str, &str) = ("services/quota/fetch.rs", "load_persisted");
    /// 已经改名的旧访问器，不该再出现。
    const PERSISTED_LEGACY_READS: &[&str] = &[".last_quota("];

    /// 去掉几个函数的函数体之后的源码（函数签名留着）。同名函数有几个就去几个。
    fn without_bodies(source: &str, functions: &[&str]) -> String {
        let mut rest = source.to_string();
        for name in functions {
            let mut searched = 0;
            while let Some(found) = rest[searched..].find(&format!("fn {name}(")) {
                let at = searched + found;
                let Some(body) = function_body(&rest[at..], name).map(str::to_string) else {
                    break;
                };
                let body_at = at + rest[at..].find(&body).unwrap_or(0);
                rest.replace_range(body_at..body_at + body.len(), "");
                searched = body_at;
            }
        }
        rest
    }

    /// `needle` 作为完整的字段 / 方法名出现了几次（后面紧跟标识符字符的不算：`.quota_gate`
    /// 不是 `.quota`）。
    fn mentions(source: &str, needle: &str) -> usize {
        source
            .match_indices(needle)
            .filter(|(at, _)| {
                // 以括号结尾的写法本身就是完整的调用
                needle.ends_with('(')
                    || !source[at + needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
            .count()
    }

    /// `name(` 的调用次数：出现的次数减去 `fn name(` 的定义。
    fn calls(source: &str, name: &str) -> usize {
        mentions(source, &format!("{name}(")) - mentions(source, &format!("fn {name}("))
    }

    /// 这个文件的生产代码里，落盘额度的读写出现在不该出现的地方：返回各处的写法。
    fn persisted_violations(relative: &str, production: &str) -> Vec<String> {
        let mut found = Vec::new();
        for legacy in PERSISTED_LEGACY_READS {
            if mentions(production, legacy) > 0 {
                found.push((*legacy).to_string());
            }
        }
        // 读：访问器自己的函数体之外，只有装回仓库的那个函数可以调
        let (loader_file, loader) = PERSISTED_LOADER;
        let mut readers = vec![PERSISTED_READ];
        if relative == loader_file {
            readers.push(loader);
        }
        if calls(&without_bodies(production, &readers), PERSISTED_READ) > 0 {
            found.push(format!("{PERSISTED_READ}("));
        }
        for persisted in PERSISTED {
            // 写：只有取数成功的那一处
            let (writer_file, writer) = persisted.writer;
            let outside = if relative == writer_file {
                without_bodies(production, &[writer])
            } else {
                production.to_string()
            };
            if calls(&outside, persisted.write) > 0 {
                found.push(format!("{}(", persisted.write));
            }
            // 字段本身：账号服务目录里只有写入方法和访问器碰
            if relative.starts_with(persisted.owner) {
                let accessors: &[&str] = if relative == persisted.store_file {
                    &[persisted.write, PERSISTED_READ]
                } else {
                    &[]
                };
                if mentions(&without_bodies(production, accessors), persisted.field) > 0 {
                    found.push(persisted.field.to_string());
                }
            }
        }
        found
    }

    #[test]
    fn persisted_quota_scanners_tell_the_loader_from_a_direct_reader() {
        let fields = "self.quota_gate.lock(); account.quota = Some(s); a.quota.clone(); quota::x()";
        assert_eq!(mentions(fields, ".quota"), 2);
        assert_eq!(mentions("state.0.last_quota(&id).await", ".last_quota("), 1);
        let twice = "fn persisted_quota(&self) -> Q { self.lock().quota.clone() }\n\
            async fn persisted_quota(m: M) -> Q { m.persisted_quota() }\nfn other() {}\n";
        let stripped = without_bodies(twice, &["persisted_quota"]);
        assert_eq!(mentions(&stripped, ".quota"), 0, "{stripped}");
        assert_eq!(calls(&stripped, "persisted_quota"), 0, "{stripped}");
        assert!(stripped.contains("fn other() {}"));

        let caught = |file: &str, source: &str| persisted_violations(file, source);
        // 账号服务目录之外：只有 `load_persisted` 可以读
        let loader = "async fn load_persisted(a: A) -> R {\n    m.persisted_quota(id).await\n}\n";
        assert!(caught("services/quota/fetch.rs", loader).is_empty());
        assert_eq!(
            caught("commands/agy_account.rs", loader),
            ["persisted_quota("],
            "同样的代码放在别的文件里就是直接读"
        );
        let beside = format!("{loader}fn other() {{ let q = manager.persisted_quota(id); }}\n");
        assert_eq!(
            caught("services/quota/fetch.rs", &beside),
            ["persisted_quota("]
        );
        assert_eq!(
            caught("tray.rs", "let q = state.0.last_quota(&id).await;"),
            [".last_quota("]
        );

        // 账号服务目录里：取数函数自己读盘（调访问器，或直接碰字段）
        let reads_disk = "pub async fn account_quota(m: M) -> R {\n\
            \x20   let cached = m.persisted_quota(&id);\n    reply(cached)\n}\n";
        assert_eq!(
            caught("services/workbuddy_account/quota.rs", reads_disk),
            ["persisted_quota("]
        );
        let reads_field = "fn quota_context(&self) -> C { C { cached: account.quota.clone() } }\n";
        for file in [
            "services/workbuddy_account/mod.rs",
            "services/workbuddy_account/quota.rs",
        ] {
            assert_eq!(caught(file, reads_field), [".quota"], "{file}");
        }
        assert_eq!(
            caught(
                "services/agy_account/keychain.rs",
                "fn peek(a: &AccountData) -> Option<Q> { a.last_quota.clone() }"
            ),
            [".last_quota"]
        );
        // 访问器和写入方法本身、取数成功处的那一次写入
        let accessors = "fn save_quota(&self, s: S) { account.quota = Some(s); }\n\
            fn persisted_quota(&self, id: &str) -> Option<S> { self.lock().get(id)?.quota.clone() }\n";
        assert!(caught("services/workbuddy_account/mod.rs", accessors).is_empty());
        let writer = "pub async fn account_quota(m: M) -> R { m.save_quota(&id, s) }\n";
        assert!(caught("services/workbuddy_account/quota.rs", writer).is_empty());
        assert_eq!(
            caught("services/workbuddy_account/mod.rs", writer),
            ["save_quota("],
            "别处调落盘的方法"
        );
        assert_eq!(
            caught(
                "commands/agy_account.rs",
                "async fn elsewhere(m: &M) { m.record_quota(id, &q).await; }"
            ),
            ["record_quota("]
        );
    }

    /// 账号表里落盘的「上一次额度」只经仓库到达读的一方：新加一个直接读账号表那份额度的
    /// 命令、托盘代码或取数函数过不了这里。
    #[test]
    fn persisted_quota_is_loaded_only_into_the_store() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        let mut loader_reads = 0;
        for path in files {
            if path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let relative = path
                .strip_prefix(&src)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let source = std::fs::read_to_string(&path).expect("read source");
            let production = production_part(&source);
            if relative == PERSISTED_LOADER.0 {
                loader_reads += calls(&production, PERSISTED_READ);
            }
            for pattern in persisted_violations(&relative, &production) {
                violations.push(format!("src/{relative}: `{pattern}`"));
            }
        }
        assert!(
            loader_reads >= PERSISTED.len(),
            "load_persisted should read every persisted account file"
        );

        assert!(
            violations.is_empty(),
            "persisted last-quota read or written outside its single loader / writer:\n  {}\n\
             The account files only back the quota store up. Readers ask \
             services::quota::last_known(app, key) (or quota::read / view_for_key); the store \
             loads the persisted copy itself through fetch::load_persisted. Write it only where \
             a live fetch succeeds.",
            violations.join("\n  ")
        );
    }

    #[test]
    fn quota_snapshots_stay_in_quota_store() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let owner_dir = src.join(OWNER_DIR);
        let holder = src.join(STORE_HOLDER);
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        files.sort();

        let mut violations = Vec::new();
        for path in files {
            // `tests.rs` 是 `#[cfg(test)]` 子模块，整个文件都是测试代码
            if path.starts_with(&owner_dir) || path.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("read source");
            for (index, line) in production_part(&source).lines().enumerate() {
                if let Some(pattern) = violation(line, path == holder) {
                    let relative = path.strip_prefix(&src).unwrap_or(&path);
                    violations.push(format!(
                        "src/{}:{}: `{pattern}`",
                        relative.display(),
                        index + 1
                    ));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "quota snapshots cached outside src/{OWNER_DIR}:\n  {}\n\
             Read quota snapshots from AppState.quota_store (quota::read / with_entry) keyed \
             by QuotaSourceKey and fetch through quota::refresh; do not keep another map of \
             SubscriptionQuota / UsageResult.",
            violations.join("\n  ")
        );
    }
}
