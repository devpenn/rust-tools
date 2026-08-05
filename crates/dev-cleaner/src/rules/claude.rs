//! Claude Code 规则:telemetry + file-history + paste-cache。
//!
//! **不清**:`projects/`(历史对话,用户需查看历史记录)。
//!
//! PLAN §1 实测:`~/.claude` 473M,projects 252M/64会话、file-history 18M、telemetry 8.2M。

use std::path::PathBuf;

use crate::core::rule::{Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// Claude Code(`~/.claude`)。
pub struct Claude;

impl ToolPaths for Claude {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.home_dir().join(".claude"))
    }

    fn data_dir(&self, _dirs: &directories::BaseDirs) -> Option<PathBuf> {
        None
    }
}

const SEVEN_DAYS: u64 = 7 * 86400;
const THIRTY_DAYS: u64 = 30 * 86400;

/// 生成 Claude Code 清理规则(Safe 层)。
///
/// - `claude_old_sessions`:30 天前的 projects 会话历史。
/// - `claude_telemetry`:7 天前的 telemetry。
/// - `claude_file_history`:30 天前的 file-history。
/// - `claude_paste_cache`:7 天前的 paste-cache。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = Claude;
    let Some(root) = tool.cache_dir(dirs) else {
        return Vec::new();
    };

    vec![
        Rule {
            id: "claude_telemetry".into(),
            tool: "claude".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Glob {
                pattern: "telemetry/*".into(),
            },
            retention: Retention::OlderThan { secs: SEVEN_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        },
        Rule {
            id: "claude_file_history".into(),
            tool: "claude".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Glob {
                pattern: "file-history/*".into(),
            },
            retention: Retention::OlderThan { secs: THIRTY_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        },
        Rule {
            id: "claude_paste_cache".into(),
            tool: "claude".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root],
            target: TargetSpec::Glob {
                pattern: "paste-cache/*".into(),
            },
            retention: Retention::OlderThan { secs: SEVEN_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        },
    ]
}
