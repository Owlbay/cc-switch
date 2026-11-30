//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（进程内、写穿式）。
//!
//! 各额度查询命令、托盘悬停、托盘面板都经统一刷新入口（[`refresh`]）取数，结果由它写入；
//! 系统托盘构建菜单时读取。不持久化，进程重启即空，由下一次自动查询或托盘悬停触发的刷新
//! 重新填充。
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

#[cfg(test)]
pub(crate) use copilot::tests::usage as copilot_usage_fixture;
pub use copilot::{CopilotQuota, COPILOT_UNIT_PREMIUM};
#[cfg(test)]
pub(crate) use failure::KEEP_LAST_GOOD_MS;
pub use failure::{classify, QuotaFailureKind, QuotaFetchError};
pub(crate) use fetch::fetch_copilot;
pub use forget::{forget_account, forget_client_login, forget_service_accounts, forget_unused};
pub use key::{QuotaAccountService, QuotaSourceKey};
pub use refresh::{
    read, refresh, refresh_interactive, tray_max_age, QuotaRequest, QuotaTrigger, Refreshed,
    TRAY_HOVER_MAX_AGE,
};
pub use source::{
    resolve, resolve_as_enabled, resolve_identified, QuotaDisplay, QuotaRuntime, QuotaSource,
    QuotaSourceSummary,
};
#[cfg(test)]
pub use store::QuotaShape;
pub use store::{QuotaEntrySummary, QuotaRaw, QuotaStore};
#[cfg(test)]
pub(crate) use tests::production_part;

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
    const STORE_WRITES: &[&str] = &[".put(", ".put_error(", ".put_at(", ".put_error_at("];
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
    ];
    /// 名字里带 quota / usage / balance、但不经刷新入口的命令，各有原因。
    const NOT_THROUGH_REFRESH: &[(&str, &str)] = &[
        (
            "agy_account_last_quota",
            "只读仓库和账号表里存下的上一次结果，不取数",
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
    const REFRESH_CALLS: &[&str] = &["quota::refresh(", "quota::refresh_interactive("];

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
