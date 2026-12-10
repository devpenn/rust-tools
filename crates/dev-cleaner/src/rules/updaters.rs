//! 更新残留规则:桌面应用 electron-updater + macOS 系统更新(Safe 层)。
//!
//! 实测(darwin,2026-09-04):
//! - electron-updater 残留 ~940M:`~/Library/Caches/{@zcodedesktop-updater,
//!   echo-music-updater,@getpaseodesktop-updater}`,内含已应用更新的
//!   `update.zip` + `pending/`。scoped 包名带 `@` 前缀,故用后缀 glob `*-updater`。
//!   更新器需要时会重新下载,删除无重建成本(仅网络流量)。
//! - macOS `~/Library/Updates` 为系统更新的下载残留,已安装即过期(本机实测为空,
//!   规则兜底防积累)。

use std::path::PathBuf;

use crate::core::rule::{Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// 更新残留(electron-updater / macOS 软件更新)。
pub struct Updaters;

impl ToolPaths for Updaters {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.cache_dir().to_path_buf())
    }

    fn data_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        Some(dirs.data_dir().to_path_buf())
    }
}

/// 生成更新残留清理规则。
///
/// - `electron_updater_cache`(Safe):`*-updater` 目录整体清理。
///   位置:macOS / Windows = cache_dir(实测 macOS 为 `~/Library/Caches`);
///   Linux electron-updater 实际在 `~/.config`,此处近似用 data_dir。
/// - `macos_software_updates`(Safe,仅 macOS):`~/Library/Updates` 内容。
///   更新包若正在下载,删除后系统会重新下载,无一致性风险。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let mut out = Vec::new();

    let updater_root = if cfg!(target_os = "linux") {
        Updaters.data_dir(dirs)
    } else {
        Updaters.cache_dir(dirs)
    };
    if let Some(root) = updater_root {
        out.push(Rule {
            id: "electron_updater_cache".into(),
            tool: "electron-updater".into(),
            tier: Tier::Safe,
            allowed_roots: vec![root],
            target: TargetSpec::Glob {
                pattern: "*-updater".into(),
            },
            retention: Retention::All,
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        });
    }

    #[cfg(target_os = "macos")]
    {
        let updates = dirs.home_dir().join("Library").join("Updates");
        out.push(Rule {
            id: "macos_software_updates".into(),
            tool: "macos".into(),
            tier: Tier::Safe,
            allowed_roots: vec![updates],
            target: TargetSpec::Glob { pattern: "*".into() },
            retention: Retention::All,
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn electron_updater_rule_uses_suffix_glob() {
        let dirs = directories::BaseDirs::new().unwrap();
        let rules = rules(&dirs);
        let r = rules
            .iter()
            .find(|r| r.id == "electron_updater_cache")
            .expect("electron_updater_cache 规则应存在");
        assert_eq!(r.tier, Tier::Safe);
        assert_eq!(
            r.target,
            TargetSpec::Glob {
                pattern: "*-updater".into()
            }
        );
        assert_eq!(r.retention, Retention::All);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_updates_rule_targets_library_updates() {
        let dirs = directories::BaseDirs::new().unwrap();
        let rules = rules(&dirs);
        let r = rules
            .iter()
            .find(|r| r.id == "macos_software_updates")
            .expect("macos_software_updates 规则应存在");
        assert_eq!(r.tier, Tier::Safe);
        assert_eq!(
            r.allowed_roots[0],
            dirs.home_dir().join("Library").join("Updates")
        );
    }
}
