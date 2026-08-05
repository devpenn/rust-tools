//! Zed 规则:hang_traces + 旧版 languages/node(Regenerable)。
//!
//! PLAN §1 实测:`~/.local/share/Zed`(macOS `~/Library/Application Support/Zed`)671M,
//! languages 419M、node 166M、extensions 60M、hang_traces。

use std::path::PathBuf;

use crate::core::rule::{ProcessGuard, Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// Zed 编辑器。
pub struct Zed;

impl ToolPaths for Zed {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.cache_dir().join("Zed"))
    }

    fn data_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.data_dir().join("Zed"))
    }
}

const THIRTY_DAYS: u64 = 30 * 86400;

/// 生成 Zed 清理规则。
///
/// - `zed_hang_traces`(Safe):崩溃追踪,All 清空。
/// - `zed_old_languages`(Regenerable):30 天前的 languages 缓存,重建 ~5min。
/// - `zed_old_node`(Regenerable):30 天前的 node 运行时,重建 ~5min。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = Zed;
    let Some(root) = tool.data_dir(dirs) else {
        return Vec::new();
    };

    vec![
        Rule {
            id: "zed_hang_traces".into(),
            tool: "zed".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Glob {
                pattern: "hang_traces/*".into(),
            },
            retention: Retention::All,
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        },
        Rule {
            id: "zed_old_languages".into(),
            tool: "zed".into(),
            tier: Tier::Regenerable,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Glob {
                pattern: "languages/*".into(),
            },
            retention: Retention::OlderThan { secs: THIRTY_DAYS },
            process_guard: Some(ProcessGuard::ProcessName {
                name: "zed".into(),
            }),
            reversible: true,
            rebuild_cost_secs: Some(300),
        },
        Rule {
            id: "zed_old_node".into(),
            tool: "zed".into(),
            tier: Tier::Regenerable,
            allowed_roots: vec![root],
            target: TargetSpec::Glob {
                pattern: "node/*".into(),
            },
            retention: Retention::OlderThan { secs: THIRTY_DAYS },
            process_guard: Some(ProcessGuard::ProcessName {
                name: "zed".into(),
            }),
            reversible: true,
            rebuild_cost_secs: Some(300),
        },
    ]
}
