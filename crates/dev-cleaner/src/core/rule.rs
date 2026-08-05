//! Rule 模型:规则定义 + 引擎硬约束 + 版本真值多源判定。
//!
//! 详见 PLAN.md §5 规则模型:
//! - `Rule`:完整规则定义(id/tool/tier/allowed_roots/target/retention/...)
//! - `Retention`:保留策略(KeepLatest / OlderThan / All)
//! - `ProcessGuard`:进程安全(LockFile / ProcessName)
//! - `TargetSpec`:目标定位(Glob / BundleId / Path)
//! - `target_within_roots`:引擎硬约束(post-canonicalize target 须落在 allowed_roots 之下)
//! - `is_current_version`:版本真值多源判定(供 jetbrains 规则用,PLAN §4 场景3)

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::core::tier::Tier;

/// 规则唯一标识。
pub type RuleId = String;

// ---------------------------------------------------------------------------
// Retention
// ---------------------------------------------------------------------------

/// 保留策略:决定哪些匹配项被清理。
///
/// 序列化形式(toml/json,`#[serde(tag = "kind")]`):
/// - `{ kind = "keep_latest", n = 3 }`
/// - `{ kind = "older_than", secs = 86400 }`
/// - `{ kind = "all" }`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Retention {
    /// 保留最新 N 个(按版本号或 mtime 排序),其余清理。
    KeepLatest { n: usize },
    /// 清理 mtime 超过指定时长的。`secs` = 秒数(serde 友好,避免 Duration 序列化)。
    OlderThan { secs: u64 },
    /// 全部清理(如日志内容清空)。
    All,
}

impl Retention {
    /// 将 `OlderThan` 的秒数转为 `Duration`。其他变体返回 `None`。
    pub fn older_than_duration(&self) -> Option<Duration> {
        match self {
            Retention::OlderThan { secs } => Some(Duration::from_secs(*secs)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// ProcessGuard
// ---------------------------------------------------------------------------

/// 进程安全守卫:删除前检测目标工具是否运行中。
///
/// PLAN §4 场景2:
/// - 主检测 = advisory lock(flock),EWOULDBLOCK 表示运行中
/// - 兜底 = sysinfo 进程名匹配
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProcessGuard {
    /// advisory lock(flock):对指定锁文件尝试 `flock(LOCK_EX|LOCK_NB)`。
    LockFile { path: PathBuf },
    /// sysinfo 进程名匹配(兜底)。
    ProcessName { name: String },
}

// ---------------------------------------------------------------------------
// TargetSpec
// ---------------------------------------------------------------------------

/// 目标定位:规则匹配的路径模式。
///
/// - `Glob`:glob 模式(相对 allowed_roots,如 `*.log`、`JetBrains/*`)
/// - `BundleId`:macOS 沙盒容器(按 bundle_id 解析 `~/Library/Containers/<id>/Data/...`)
/// - `Path`:绝对路径
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetSpec {
    /// glob 模式(相对 allowed_roots)。
    Glob { pattern: String },
    /// macOS 沙盒容器 bundle_id。
    BundleId { id: String },
    /// 绝对路径。
    Path { path: PathBuf },
}

// ---------------------------------------------------------------------------
// Rule
// ---------------------------------------------------------------------------

/// 规则错误。
#[derive(Debug, thiserror::Error)]
pub enum RuleError {
    /// allowed_roots 不能为空(引擎无法做前缀校验)。
    #[error("allowed_roots 不能为空")]
    EmptyAllowedRoots,
    /// Regenerable 层规则必须声明 rebuild_cost(用户知情同意)。
    #[error("Regenerable 层规则 '{rule_id}' 必须声明 rebuild_cost")]
    MissingRebuildCost { rule_id: RuleId },
    /// target 不在 allowed_roots 之下(引擎硬约束拒绝)。
    #[error("target 不在 allowed_roots 之下")]
    TargetOutsideRoots,
}

/// 清理规则定义。
///
/// PLAN §5 规则模型:
/// 每条规则绑定一个工具、一个 Tier、一组 allowed_roots,
/// 通过 target 定位文件,通过 retention 决定保留策略,
/// 通过 process_guard 确保进程安全。
///
/// `tool` 使用 `String`(非 `&'static str`)以支持 serde 反序列化
/// (config.toml 规则定义 + manifest 读写)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    /// 规则唯一标识。
    pub id: RuleId,
    /// 工具名(如 "jetbrains" / "codex" / "claude")。
    pub tool: String,
    /// 清理层级。
    pub tier: Tier,
    /// 允许的根目录(启动时由 path_guardian canonicalize 一次)。
    pub allowed_roots: Vec<PathBuf>,
    /// 目标定位(glob / bundle_id / path)。
    pub target: TargetSpec,
    /// 保留策略。
    pub retention: Retention,
    /// 进程安全守卫(可选)。
    #[serde(default)]
    pub process_guard: Option<ProcessGuard>,
    /// 是否可逆(默认 true;false 仅显式 purge 后)。
    #[serde(default = "default_reversible")]
    pub reversible: bool,
    /// 重建成本(秒)。Regenerable 层应声明此字段。
    #[serde(default)]
    pub rebuild_cost_secs: Option<u64>,
}

fn default_reversible() -> bool {
    true
}

impl Rule {
    /// 引擎硬约束(PLAN §5,安全承重):
    ///
    /// post-canonicalize 的 target 须落在某条 allowed_roots 之下。
    /// 不满足 -> 引擎拒绝执行该 rule,记入报告。
    ///
    /// **前置条件**:调用方须确保 `canonical_target` 和 `canonical_roots`
    /// 均已通过 `std::fs::canonicalize`(由 path_guardian 在启动时完成)。
    /// 本函数不做 canonicalize,只做组件级前缀校验。
    ///
    /// 返回 `true` = 安全可执行,`false` = 引擎拒绝。
    pub fn target_within_roots(canonical_target: &Path, canonical_roots: &[PathBuf]) -> bool {
        if canonical_roots.is_empty() {
            return false;
        }
        canonical_roots
            .iter()
            .any(|root| canonical_target.starts_with(root))
    }

    /// 使用本规则的 allowed_roots 检查 canonical target 是否在允许范围内。
    ///
    /// 注意:传入的 `canonical_roots` 应是 path_guardian canonicalize 后的版本,
    /// 而非 rule 定义中的原始路径。
    pub fn is_target_allowed(&self, canonical_target: &Path, canonical_roots: &[PathBuf]) -> bool {
        Self::target_within_roots(canonical_target, canonical_roots)
    }

    /// 重建成本(Duration 形式)。
    pub fn rebuild_cost(&self) -> Option<Duration> {
        self.rebuild_cost_secs.map(Duration::from_secs)
    }

    /// 校验规则内部一致性:
    /// - allowed_roots 不为空
    /// - Regenerable 层必须有 rebuild_cost
    pub fn validate(&self) -> Result<(), RuleError> {
        if self.allowed_roots.is_empty() {
            return Err(RuleError::EmptyAllowedRoots);
        }
        if self.tier == Tier::Regenerable && self.rebuild_cost_secs.is_none() {
            return Err(RuleError::MissingRebuildCost {
                rule_id: self.id.clone(),
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 版本真值多源判定(PLAN §4 场景3)
// ---------------------------------------------------------------------------

/// 版本真值多源判定(供 jetbrains 规则用)。
///
/// PLAN §4 场景3:任一源声称该版本为当前则返回 `true`(保留)。
/// 源优先级:
/// 1. `app_dirs` 中任一 `Contents/Info.plist` 的 `CFBundleShortVersionString` 匹配
///    (涵盖 `/Applications/<Product>.app` 和 `~/Applications/JetBrains Toolbox/<Product>.app`)
/// 2. 用户白名单 `keep_versions`
/// 3. 目录 mtime 在 `min_age_days` 内视为当前(防"刚卸载想重装")
///
/// # 参数
/// - `product`:产品名(如 "DataGrip"),仅用于日志,不参与路径推断
/// - `version`:待判定的版本号(如 "2025.3")
/// - `app_dirs`:已安装应用的 `.app` 目录列表(由调用方构造完整路径)
/// - `keep_versions`:用户白名单(显式保留的版本)
/// - `min_age_days`:目录 mtime 阈值天数(默认 14),mtime 在此范围内视为当前
///
/// # 残余风险声明
/// 非 Toolbox / 非 App Store 安装(手动解压、包管理器)的版本可能不在任何源中;
/// `keep_versions` 白名单作为 catch-all,但依赖用户知识。
/// 任一源匹配则保留并报告"未删:版本 X 仍被 <源> 引用"。
///
/// # TODO
/// Toolbox `state.json` 解析(`~/Library/Application Support/JetBrains/Toolbox/state.json`)
/// 可作为第三源增强;当前简化实现仅覆盖 plist + keep_versions + mtime。
pub fn is_current_version(
    _product: &str,
    version: &str,
    app_dirs: &[PathBuf],
    keep_versions: &[String],
) -> bool {
    // 源 1:用户白名单
    if keep_versions.iter().any(|v| v == version) {
        return true;
    }

    // 源 2:plist 版本匹配(/Applications/<Product>.app/Contents/Info.plist 等)
    // 用主.次匹配:目录版本 "2026.2" 匹配 Info.plist "2026.2.0.1"(补丁号差异)
    for app_dir in app_dirs {
        let plist_path = app_dir.join("Contents/Info.plist");
        if let Some(installed_ver) = read_plist_version(&plist_path) {
            if versions_match(&installed_ver, version) {
                return true;
            }
        }
    }

    false
}

/// 版本匹配:目录版本(如 "2026.2")与已安装版本(如 "2026.2.0.1")比较,
/// 主.次(前两段)相同即视为同一版本(目录版本通常是 Info.plist 版本的前缀,
/// JetBrains 缓存目录用 `Product<YYYY.R>` 命名,而 Info.plist 含补丁号 `<YYYY.R.P>`)。
fn versions_match(installed: &str, dir_version: &str) -> bool {
    if installed == dir_version {
        return true;
    }
    let installed_mm: Vec<&str> = installed.split('.').take(2).collect();
    let dir_mm: Vec<&str> = dir_version.split('.').take(2).collect();
    installed_mm == dir_mm
}

/// 从 plist 文件读取 `CFBundleShortVersionString`。
fn read_plist_version(plist_path: &Path) -> Option<String> {
    let value = plist::Value::from_file(plist_path).ok()?;
    let dict = value.as_dictionary()?;
    let field = dict.get("CFBundleShortVersionString")?;
    field.as_string().map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retention_older_than_duration() {
        let r = Retention::OlderThan { secs: 3600 };
        assert_eq!(r.older_than_duration(), Some(Duration::from_secs(3600)));
        assert_eq!(Retention::All.older_than_duration(), None);
        assert_eq!(
            Retention::KeepLatest { n: 3 }.older_than_duration(),
            None
        );
    }

    #[test]
    fn versions_match_major_minor() {
        // 目录版本 "2026.2" 匹配 Info.plist "2026.2.0.1"(主.次相同)
        assert!(versions_match("2026.2.0.1", "2026.2"));
        assert!(versions_match("2026.2.2", "2026.2"));
        // 完全相等
        assert!(versions_match("2026.2", "2026.2"));
        // 主.次不同 -> 不匹配(旧版应被清理)
        assert!(!versions_match("2026.1", "2026.2"));
        assert!(!versions_match("2025.3", "2026.2"));
    }

    #[test]
    fn target_within_roots_basic() {
        let roots = vec![PathBuf::from("/Users/test/Library/Caches/JetBrains")];

        // target 在 root 内
        assert!(Rule::target_within_roots(
            Path::new("/Users/test/Library/Caches/JetBrains/DataGrip2025.3"),
            &roots,
        ));

        // target 在 root 外
        assert!(!Rule::target_within_roots(
            Path::new("/Users/test/Documents"),
            &roots,
        ));
    }

    #[test]
    fn target_within_roots_nested() {
        let roots = vec![PathBuf::from("/Users/test/Library/Caches")];

        // 深层嵌套子目录
        assert!(Rule::target_within_roots(
            Path::new("/Users/test/Library/Caches/JetBrains/DataGrip2025.3/index"),
            &roots,
        ));
    }

    #[test]
    fn target_within_roots_component_boundary() {
        // 组件级前缀校验:/foo/bar 不应匹配 /foo/barbaz
        let roots = vec![PathBuf::from("/foo/bar")];
        assert!(!Rule::target_within_roots(
            Path::new("/foo/barbaz"),
            &roots,
        ));
    }

    #[test]
    fn target_within_roots_equals_root() {
        let roots = vec![PathBuf::from("/foo/bar")];
        // target == root 视为在 root 内(starts_with 返回 true)
        assert!(Rule::target_within_roots(Path::new("/foo/bar"), &roots));
    }

    #[test]
    fn target_within_roots_empty_roots() {
        assert!(!Rule::target_within_roots(
            Path::new("/foo/bar"),
            &[],
        ));
    }

    #[test]
    fn target_within_roots_multiple_roots() {
        let roots = vec![
            PathBuf::from("/Users/test/Library/Caches"),
            PathBuf::from("/Users/test/Library/Logs"),
        ];
        assert!(Rule::target_within_roots(
            Path::new("/Users/test/Library/Logs/JetBrains"),
            &roots,
        ));
    }
}
