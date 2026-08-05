//! JetBrains 规则:旧版目录(多源版本真值)+ 日志 + 当前版缓存(opt-in)。
//!
//! PLAN §1 实测:`~/Library/Caches/JetBrains` ~20G,旧版残留 ~5G 可清理。
//! - IntelliJIdea2025.3(3.9G)、DataGrip2025.3(1.0G)为旧版残留。
//! - 当前版:IntelliJIdea2026.x、DataGrip2026.x。
//!
//! 版本真值多源判定见 `core::rule::is_current_version`(PLAN §4 场景3):
//! 引擎执行 `jetbrains_old_versions` 时,须对每个匹配目录调用 `is_current_version`,
//! 跳过当前版,只清理旧版残留。

use std::path::PathBuf;

use crate::core::rule::{ProcessGuard, Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// JetBrains 工具集(IntelliJ IDEA / DataGrip 等)。
pub struct JetBrains;

impl ToolPaths for JetBrains {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.cache_dir().join("JetBrains"))
    }

    fn data_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.data_dir().join("JetBrains"))
    }

    fn logs_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        // macOS: ~/Library/Logs/JetBrains
        // Linux: ~/.cache/JetBrains/<Product>/log(简化为 cache_dir 下)
        // Windows: %LOCALAPPDATA%\JetBrains\log
        #[cfg(target_os = "macos")]
        {
            Some(dirs.home_dir().join("Library").join("Logs").join("JetBrains"))
        }
        #[cfg(not(target_os = "macos"))]
        {
            Some(dirs.cache_dir().join("JetBrains").join("log"))
        }
    }
}

const SEVEN_DAYS: u64 = 7 * 86400;

/// 生成 JetBrains 清理规则。
///
/// - `jetbrains_old_versions`(Safe):旧版残留目录。Glob `*` 匹配所有产品版本目录,
///   retention = All 表示"匹配项全部清理",但引擎执行时须对每个匹配目录调用
///   `is_current_version`(多源版本真值),跳过当前版,只删旧版(如 2025.3)。
/// - `jetbrains_logs`(Safe):日志目录,清理 7 天前内容。
/// - `jetbrains_current_cache`(Regenerable):当前版缓存(opt-in),重建索引 ~15min。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = JetBrains;
    let cache_root = tool.cache_dir(dirs);
    let logs_root = tool.logs_dir(dirs);

    let mut out = Vec::new();

    if let Some(root) = cache_root.clone() {
        // 旧版残留目录(Safe):Glob `*` 匹配所有产品版本目录。
        // 执行层用 is_current_version 过滤当前版,只删旧版。
        out.push(Rule {
            id: "jetbrains_old_versions".into(),
            tool: "jetbrains".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::All,
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        });

        // 当前版缓存(Regenerable,opt-in):重建索引成本 ~15min。
        out.push(Rule {
            id: "jetbrains_current_cache".into(),
            tool: "jetbrains".into(),
            tier: Tier::Regenerable,
            allowed_roots: vec![root],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::All,
            process_guard: Some(ProcessGuard::ProcessName {
                name: "IntelliJ IDEA".into(),
            }),
            reversible: true,
            rebuild_cost_secs: Some(900),
        });
    }

    if let Some(root) = logs_root {
        // 日志(Safe):清理 7 天前的日志内容。
        out.push(Rule {
            id: "jetbrains_logs".into(),
            tool: "jetbrains".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::OlderThan { secs: SEVEN_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        });
    }

    out
}
