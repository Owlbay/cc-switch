//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（进程内、写穿式）。
//!
//! 各额度查询命令拿到结果时写入；系统托盘构建菜单时读取。不持久化，进程重启即空，
//! 由下一次自动查询或托盘悬停触发的刷新重新填充。
//!
//! 额度快照只放在这里：`tests::quota_snapshots_stay_in_quota_store` 会在别的文件自己
//! 攒一份额度缓存时让构建失败。

mod key;
mod store;

pub use key::{QuotaAccountService, QuotaSourceKey};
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
