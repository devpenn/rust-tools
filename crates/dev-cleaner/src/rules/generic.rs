//! 通用缓存规则:npm / Go / Homebrew / Cargo / pip(Regenerable 层)。
//!
//! PLAN §1 实测额外缓存:npm 2.1G、Go 1.4G+680M、Homebrew 780M、Cargo 196M、pip 30M。

use std::path::PathBuf;

use crate::core::rule::{Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// 通用工具集合(多工具路径,ToolPaths 返回 None)。
pub struct Generic;

impl ToolPaths for Generic {
    fn cache_dir(&self, _dirs: &directories::BaseDirs) -> Option<PathBuf> {
        None
    }
    fn data_dir(&self, _dirs: &directories::BaseDirs) -> Option<PathBuf> {
        None
    }
}

const THIRTY_DAYS: u64 = 30 * 86400;

/// 生成通用缓存清理规则(Regenerable 层,opt-in)。
///
/// - `npm_cache`:`~/.npm`,All,重建 ~1min。
/// - `go_mod_cache`:`~/go/pkg/mod`,30 天前,重建 ~5min。
/// - `go_build_cache`:`<cache>/go-build`,30 天前,重建 ~5min。
/// - `homebrew_cache`:`<cache>/Homebrew`(macOS),30 天前,重建 ~1min。
/// - `cargo_registry`:`~/.cargo/registry`,30 天前,重建 ~1min。
/// - `pip_cache`:`<cache>/pip`,30 天前,重建 ~1min。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let home = dirs.home_dir();
    let mut out = Vec::new();

    // npm ~/.npm
    let npm_root = home.join(".npm");
    out.push(Rule {
        id: "npm_cache".into(),
        tool: "npm".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![npm_root],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(60),
    });

    // Go ~/go/pkg/mod
    let go_mod = home.join("go/pkg/mod");
    out.push(Rule {
        id: "go_mod_cache".into(),
        tool: "go".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![go_mod],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::OlderThan { secs: THIRTY_DAYS },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(300),
    });

    // Go build cache + Homebrew + pip(均在 cache_dir 下)
    let cache = dirs.cache_dir();

    // Go build <cache>/go-build
    let go_build = cache.join("go-build");
    out.push(Rule {
        id: "go_build_cache".into(),
        tool: "go".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![go_build],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::OlderThan { secs: THIRTY_DAYS },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(300),
    });

    // Yarn <cache>/Yarn(与 npm 同类:内容寻址包缓存;实测 1.7G)
    let yarn = cache.join("Yarn");
    out.push(Rule {
        id: "yarn_cache".into(),
        tool: "yarn".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![yarn],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(60),
    });

    // Homebrew(macOS only)
    #[cfg(target_os = "macos")]
    {
        let homebrew = cache.join("Homebrew");
        out.push(Rule {
            id: "homebrew_cache".into(),
            tool: "homebrew".into(),
            tier: Tier::Regenerable,
            allowed_roots: vec![homebrew],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::OlderThan { secs: THIRTY_DAYS },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: Some(60),
        });

        // 旧版 portable-ruby(等效 `brew cleanup`,实测 4 个旧版 ~140M)。
        // Homebrew 只用最新版,KeepLatest(1) 按 mtime 保留当前版、清旧版。
        // 路径按官方 ARM 布局 /opt/homebrew;Intel 布局(/usr/local)在系统卷侧被
        // path_guardian 拒绝,规则自然空转,不做特判。
        let portable_ruby = PathBuf::from("/opt/homebrew/Library/Homebrew/vendor/portable-ruby");
        out.push(Rule {
            id: "homebrew_portable_ruby".into(),
            tool: "homebrew".into(),
            tier: Tier::Safe,
            allowed_roots: vec![portable_ruby],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::KeepLatest { n: 1 },
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        });
    }

    // pip <cache>/pip
    let pip = cache.join("pip");
    out.push(Rule {
        id: "pip_cache".into(),
        tool: "pip".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![pip],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::OlderThan { secs: THIRTY_DAYS },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(60),
    });

    // Cargo ~/.cargo/registry
    let cargo = home.join(".cargo/registry");
    out.push(Rule {
        id: "cargo_registry".into(),
        tool: "cargo".into(),
        tier: Tier::Regenerable,
        allowed_roots: vec![cargo],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::OlderThan { secs: THIRTY_DAYS },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: Some(60),
    });

    out
}
