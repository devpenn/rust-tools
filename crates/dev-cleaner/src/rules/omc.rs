//! oh-my-claudecode 规则:旧版本缓存(KeepLatest 1)。
//!
//! PLAN §1 实测:`~/.claude/plugins/cache/omc/oh-my-claudecode` 47M,更新累积旧版本目录。

use std::path::PathBuf;

use crate::core::rule::{Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// oh-my-claudecode 插件缓存。
pub struct Omc;

impl ToolPaths for Omc {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(
            dirs.home_dir()
                .join(".claude")
                .join("plugins")
                .join("cache")
                .join("omc"),
        )
    }

    fn data_dir(&self, _dirs: &directories::BaseDirs) -> Option<PathBuf> {
        None
    }
}

/// 生成 OMC 清理规则(Safe 层)。
///
/// - `omc_old_versions`:KeepLatest(1),保留最新版本目录,清理旧版本。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = Omc;
    let Some(root) = tool.cache_dir(dirs) else {
        return Vec::new();
    };

    vec![Rule {
        id: "omc_old_versions".into(),
        tool: "omc".into(),
        tier: Tier::Safe,
        allowed_roots: vec![root],
        target: TargetSpec::Glob {
            pattern: "oh-my-claudecode/*".into(),
        },
        retention: Retention::KeepLatest { n: 1 },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    }]
}
