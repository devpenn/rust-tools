//! 规则模块:每个工具一组规则,实现 `ToolPaths` trait + `Rule` 定义。
//!
//! 由并行 agent 填充:
//! - `jetbrains`: 旧版目录(多源版本真值)、日志
//! - `codex`: logs_2.sqlite(进程未运行时整文件 trash)、sessions、shell_snapshots
//! - `claude`: 过期 projects 会话、telemetry、file-history、paste-cache
//! - `omc`: 旧版本缓存(KeepLatest 1)
//! - `zed`: hang_traces、旧版 languages/node
//! - `ccswitch`: WebKit/Caches 内容(按 bundle_id 解析沙盒容器)
//! - `updaters`: electron-updater 残留(`*-updater`)、macOS `~/Library/Updates`
//! - `generic`: npm / Yarn / Go / Homebrew(缓存 + 旧版 portable-ruby)/ Cargo / pip

pub mod jetbrains;
pub mod codex;
pub mod claude;
pub mod omc;
pub mod zed;
pub mod ccswitch;
pub mod updaters;
pub mod generic;

use std::path::PathBuf;

use crate::core::rule::Rule;

/// 工具路径抽象:跨平台解析工具的 cache/data/logs 目录。
///
/// 使用 `directories::BaseDirs` 避免硬编码 `~/Library/Caches`(PLAN §7 跨平台策略):
/// - macOS: cache = `~/Library/Caches`, data = `~/Library/Application Support`
/// - Linux: cache = `~/.cache`, data = `~/.local/share`
/// - Windows: cache = `%LOCALAPPDATA%`, data = `%APPDATA%`
///
/// 每个工具模块实现本 trait,`rules()` 函数通过 trait 方法解析路径,
/// 保证路径不硬编码平台特定前缀。
pub trait ToolPaths {
    /// 工具缓存目录(可清理的重生成数据)。
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf>;
    /// 工具数据目录(配置/状态,谨慎清理)。
    fn data_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf>;
    /// 工具日志目录(默认 None,工具无独立日志目录时)。
    fn logs_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        let _ = dirs;
        None
    }
}

/// 汇总所有工具的清理规则。
///
/// 每个工具模块提供 `rules(dirs) -> Vec<Rule>`,本函数聚合所有规则。
/// 引擎按 Tier(Safe / Regenerable / Discovery)分层执行(PLAN §5)。
pub fn all_rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let mut rules = Vec::new();
    rules.extend(jetbrains::rules(dirs));
    rules.extend(codex::rules(dirs));
    rules.extend(claude::rules(dirs));
    rules.extend(omc::rules(dirs));
    rules.extend(zed::rules(dirs));
    rules.extend(ccswitch::rules(dirs));
    rules.extend(updaters::rules(dirs));
    rules.extend(generic::rules(dirs));
    rules
}
