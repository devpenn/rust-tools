//! Codex 规则:logs_2.sqlite(运行日志,进程未运行时整文件 trash)+ shell_snapshots。
//!
//! **不清**:`sessions/`(历史对话,用户需查看历史记录)。
//!
//! PLAN §1 实测:`~/.codex` 172M,logs_2.sqlite 80M(带 WAL)。
//! SQLite 专项:进程未运行 -> 整文件 rename;运行中 -> 跳过(PLAN §4 场景2)。

use std::path::PathBuf;

use crate::core::rule::{ProcessGuard, Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// Codex CLI(`~/.codex`)。
pub struct Codex;

impl ToolPaths for Codex {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        // Codex 数据全在 ~/.codex(非标准 cache 目录),用 home_dir 拼接。
        Some(dirs.home_dir().join(".codex"))
    }

    fn data_dir(&self, _dirs: &directories::BaseDirs) -> Option<PathBuf> {
        None
    }
}

const THIRTY_DAYS: u64 = 30 * 86400;

/// 生成 Codex 清理规则(Safe 层)。
///
/// - `codex_logs`:`logs_2.sqlite`(80M,带 WAL),进程未运行时整文件 trash。
///   process_guard 检测 codex 进程;retention = All(进程未运行时整文件清理)。
/// - `codex_sessions`:30 天前的会话记录。
/// - `codex_shell_snapshots`:30 天前的 shell 快照。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = Codex;
    let Some(root) = tool.cache_dir(dirs) else {
        return Vec::new();
    };

    vec![
        Rule {
            id: "codex_logs".into(),
            tool: "codex".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root.clone()],
            target: TargetSpec::Path {
                path: root.join("logs_2.sqlite"),
            },
            retention: Retention::All,
            process_guard: Some(ProcessGuard::ProcessName {
                name: "codex".into(),
            }),
            reversible: true,
            rebuild_cost_secs: None,
        },
        Rule {
            id: "codex_shell_snapshots".into(),
            tool: "codex".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root],
            target: TargetSpec::Glob {
                pattern: "shell_snapshots/*".into(),
            },
            retention: Retention::OlderThan { secs: THIRTY_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        },
    ]
}
