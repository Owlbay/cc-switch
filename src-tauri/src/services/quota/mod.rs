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

mod failure;
mod forget;
mod key;
mod refresh;
mod source;
mod store;

pub use failure::{classify, QuotaFailureKind, QuotaFetchError};
pub use forget::{forget_account, forget_client_login, forget_service_accounts, forget_unused};
pub use key::{QuotaAccountService, QuotaSourceKey};
pub use refresh::{
    read, refresh, refresh_interactive, tray_max_age, QuotaRequest, QuotaTrigger,
    TRAY_HOVER_MAX_AGE,
};
pub use source::{resolve, QuotaDisplay, QuotaRuntime, QuotaSource};
#[cfg(test)]
pub use store::QuotaShape;
pub use store::{QuotaEntrySummary, QuotaRaw, QuotaStore};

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
        "QuotaEntry>",
        "QuotaRaw>",
    ];

    const CFG_TEST: &str = "#[cfg(test)]";

    /// 生产代码：把每个 `#[cfg(test)]` 和紧跟着的那一项（`mod … { … }`、函数、`use …;`）
    /// 抹成空白，其余原样留着——文件中间有一段测试代码，后面的生产代码照样要查。
    /// 换行保留，行号对得上原文件。
    fn production_part(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = String::with_capacity(source.len());
        let mut kept_from = 0;
        let mut search_from = 0;
        while let Some(found) = source[search_from..].find(CFG_TEST) {
            let start = search_from + found;
            // 这一项到哪里结束：先遇到 `;` 就到它，先遇到 `{` 就到配对的 `}`
            let mut depth = 0usize;
            let mut end = bytes.len();
            for (offset, byte) in bytes[start + CFG_TEST.len()..].iter().enumerate() {
                match byte {
                    b'{' => depth += 1,
                    b'}' if depth > 0 => {
                        depth -= 1;
                        if depth == 0 {
                            end = start + CFG_TEST.len() + offset + 1;
                            break;
                        }
                    }
                    b';' if depth == 0 => {
                        end = start + CFG_TEST.len() + offset + 1;
                        break;
                    }
                    _ => {}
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
