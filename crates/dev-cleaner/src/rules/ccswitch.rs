//! ccswitch 规则:macOS 沙盒容器 Caches/WebKit 内容(按 bundle_id 解析)。
//!
//! PLAN §1 实测:`~/Library/Containers/com.ccswitch.desktop/Data/Library/{Caches,WebKit}`。
//! 仅 macOS 适用(沙盒容器为 macOS 特性)。

use std::path::PathBuf;

use crate::core::rule::{Retention, Rule, TargetSpec};
use crate::core::tier::Tier;
use crate::rules::ToolPaths;

/// ccswitch(macOS 沙盒应用)。
pub struct CcSwitch;

const BUNDLE_ID: &str = "com.ccswitch.desktop";

impl ToolPaths for CcSwitch {
    fn cache_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            Some(
                dirs.home_dir()
                    .join("Library/Containers")
                    .join(BUNDLE_ID)
                    .join("Data/Library/Caches"),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn data_dir(&self, dirs: &directories::BaseDirs) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            Some(
                dirs.home_dir()
                    .join("Library/Containers")
                    .join(BUNDLE_ID)
                    .join("Data"),
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}

/// 生成 ccswitch 清理规则(Safe 层,仅 macOS)。
///
/// - `ccswitch_caches`:BundleId target,清空容器内 Caches 和 WebKit 内容。
///   非 macOS 平台返回空(沙盒容器为 macOS 特性)。
pub fn rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let tool = CcSwitch;
    let caches = tool.cache_dir(dirs);
    let data = tool.data_dir(dirs);
    match (caches, data) {
        (Some(caches), Some(data)) => {
            let webkit = data.join("Library/WebKit");
            vec![Rule {
                id: "ccswitch_caches".into(),
                tool: "ccswitch".into(),
                tier: Tier::Safe,
                allowed_roots: vec![caches, webkit],
                target: TargetSpec::BundleId {
                    id: BUNDLE_ID.into(),
                },
                retention: Retention::All,
                process_guard: None,
                reversible: true,
                rebuild_cost_secs: None,
            }]
        }
        _ => Vec::new(),
    }
}
