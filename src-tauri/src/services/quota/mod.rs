//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（进程内、写穿式）。
//!
//! 各额度查询命令拿到结果时写入；系统托盘构建菜单时读取。不持久化，进程重启即空，
//! 由下一次自动查询或托盘悬停触发的刷新重新填充。
//!
//! 额度快照只放在这里：`tests::quota_snapshots_stay_in_quota_store` 会在别的文件自己
//! 攒一份额度缓存时让构建失败。
//!
//! “这张卡的额度属于谁”也只在这里解析（[`resolve`]）：托盘、脚本查询的写仓库处、供应商卡片
//! 用的是同一份结果，`tests::quota_source_is_resolved_only_here` 守着这条边界。

mod key;
mod source;
mod store;

pub use key::{QuotaAccountService, QuotaSourceKey};
pub use source::{resolve, QuotaDisplay, QuotaRuntime, QuotaSource};
// 条目、形状、失败类别是给来源解析、失败分类、统一刷新入口用的，托盘目前只经闭包借用
#[allow(unused_imports)]
pub use store::{
    QuotaEntry, QuotaEntrySummary, QuotaFailureKind, QuotaRaw, QuotaShape, QuotaStore,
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
        "QuotaEntry>",
        "QuotaRaw>",
    ];

    /// 第一个 `#[cfg(test)]` 之前的生产代码；测试里可以自己建仓库。
    fn production_part(source: &str) -> &str {
        source
            .find("#[cfg(test)]")
            .map_or(source, |end| &source[..end])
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
             quota lives under (and QuotaSourceKey::is_official_account for the manual-only \
             policy); do not re-derive it from usage_script, templates or account bindings.",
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
             Read and write quota snapshots through AppState.quota_store \
             (QuotaStore::put / with_entry / invalidate) keyed by QuotaSourceKey; \
             do not keep another map of SubscriptionQuota / UsageResult.",
            violations.join("\n  ")
        );
    }
}
