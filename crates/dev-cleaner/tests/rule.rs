//! Rule 模型集成测试。
//!
//! 覆盖(PLAN §10):
//! - Tier 序列化/反序列化 round-trip
//! - Retention 各变体序列化
//! - target_within_roots:target 在 root 内/外/嵌套子目录
//! - 版本判定:keep_versions / plist / mtime 各源
//! - Rule 序列化 round-trip(JSON + TOML,模拟 config.toml 规则定义)

use std::path::{Path, PathBuf};

use rstest::*;

use dev_cleaner::core::rule::*;
use dev_cleaner::core::tier::Tier;

// ===========================================================================
// 辅助函数
// ===========================================================================

/// 在 app_dir 下创建 Contents/Info.plist,写入指定版本号。
fn write_test_plist(app_dir: &Path, version: &str) {
    let contents_dir = app_dir.join("Contents");
    std::fs::create_dir_all(&contents_dir).unwrap();
    let plist_path = contents_dir.join("Info.plist");

    let mut dict = plist::Dictionary::new();
    dict.insert(
        "CFBundleShortVersionString".to_string(),
        plist::Value::String(version.to_string()),
    );
    plist::Value::Dictionary(dict)
        .to_file_xml(&plist_path)
        .unwrap();
}

// ===========================================================================
// Tier 序列化 round-trip
// ===========================================================================

#[rstest]
#[case::safe(Tier::Safe, "\"safe\"")]
#[case::regenerable(Tier::Regenerable, "\"regenerable\"")]
#[case::discovery(Tier::Discovery, "\"discovery\"")]
fn tier_serde_roundtrip(#[case] tier: Tier, #[case] expected_json: &str) {
    // 序列化
    let json = serde_json::to_string(&tier).unwrap();
    assert_eq!(json, expected_json);

    // 反序列化
    let back: Tier = serde_json::from_str(&json).unwrap();
    assert_eq!(tier, back);
}

#[test]
fn tier_default_is_safe() {
    assert_eq!(Tier::default(), Tier::Safe);
}

// ===========================================================================
// Retention 各变体序列化
// ===========================================================================

#[test]
fn retention_keep_latest_serde() {
    let r = Retention::KeepLatest { n: 5 };
    let json = serde_json::to_string(&r).unwrap();
    assert!(json.contains("\"kind\":\"keep_latest\""));
    assert!(json.contains("\"n\":5"));

    let back: Retention = serde_json::from_str(&json).unwrap();
    assert_eq!(r, back);
}

#[test]
fn retention_older_than_serde() {
    let r = Retention::OlderThan { secs: 86400 };
    let json = serde_json::to_string(&r).unwrap();
    assert!(json.contains("\"kind\":\"older_than\""));
    assert!(json.contains("\"secs\":86400"));

    let back: Retention = serde_json::from_str(&json).unwrap();
    assert_eq!(r, back);
}

#[test]
fn retention_all_serde() {
    let r = Retention::All;
    let json = serde_json::to_string(&r).unwrap();
    assert_eq!(json, r#"{"kind":"all"}"#);

    let back: Retention = serde_json::from_str(&json).unwrap();
    assert_eq!(r, back);
}

// ===========================================================================
// ProcessGuard / TargetSpec 序列化
// ===========================================================================

#[test]
fn process_guard_serde() {
    let g = ProcessGuard::LockFile {
        path: PathBuf::from("/tmp/.lock"),
    };
    let json = serde_json::to_string(&g).unwrap();
    assert!(json.contains("\"kind\":\"lock_file\""));
    let back: ProcessGuard = serde_json::from_str(&json).unwrap();
    assert_eq!(g, back);

    let g = ProcessGuard::ProcessName {
        name: "datagrip".to_string(),
    };
    let json = serde_json::to_string(&g).unwrap();
    assert!(json.contains("\"kind\":\"process_name\""));
    let back: ProcessGuard = serde_json::from_str(&json).unwrap();
    assert_eq!(g, back);
}

#[test]
fn target_spec_serde() {
    let t = TargetSpec::Glob {
        pattern: "*.log".to_string(),
    };
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("\"kind\":\"glob\""));
    let back: TargetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(t, back);

    let t = TargetSpec::BundleId {
        id: "com.ccswitch.desktop".to_string(),
    };
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("\"kind\":\"bundle_id\""));
    let back: TargetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(t, back);

    let t = TargetSpec::Path {
        path: PathBuf::from("/abs/path"),
    };
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("\"kind\":\"path\""));
    let back: TargetSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(t, back);
}

// ===========================================================================
// target_within_roots(引擎硬约束)
// ===========================================================================

#[rstest]
// target 在 root 内 -> true
#[case::inside(
    "/root/cache/target",
    &["/root/cache"],
    true,
)]
// target 在 root 外 -> false
#[case::outside(
    "/other/path",
    &["/root/cache"],
    false,
)]
// 嵌套子目录 -> true
#[case::nested(
    "/root/cache/a/b/c/deep",
    &["/root/cache"],
    true,
)]
// 组件边界: /foo/bar 不匹配 /foo/barbaz -> false
#[case::component_boundary(
    "/foo/barbaz",
    &["/foo/bar"],
    false,
)]
// target == root -> true
#[case::equals_root(
    "/foo/bar",
    &["/foo/bar"],
    true,
)]
// 空 roots -> false
#[case::empty_roots(
    "/foo/bar",
    &[],
    false,
)]
// 多 root 匹配第二个 -> true
#[case::multi_root(
    "/logs/jetbrains",
    &["/cache", "/logs"],
    true,
)]
// 多 root 都不匹配 -> false
#[case::multi_root_no_match(
    "/other",
    &["/cache", "/logs"],
    false,
)]
fn target_within_roots_cases(
    #[case] target: &str,
    #[case] roots: &[&str],
    #[case] expected: bool,
) {
    let roots: Vec<PathBuf> = roots.iter().map(PathBuf::from).collect();
    assert_eq!(
        Rule::target_within_roots(Path::new(target), &roots),
        expected,
    );
}

// ===========================================================================
// 版本真值多源判定(PLAN §4 场景3)
// ===========================================================================

/// keep_versions 匹配 -> true
#[test]
fn version_keep_versions_match() {
    let result = is_current_version("DataGrip", "2025.3", &[], &["2025.3".to_string()]);
    assert!(result, "keep_versions 匹配应返回 true(保留)");
}

/// keep_versions 不匹配 + 无 app_dirs -> false
#[test]
fn version_keep_versions_no_match_no_dirs() {
    let result = is_current_version("DataGrip", "2025.3", &[], &["2026.1".to_string()]);
    assert!(!result, "无任何源声称当前应返回 false(可清理)");
}

/// plist 版本匹配 -> true
#[test]
fn version_plist_match() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app_dir = tmp.path().to_path_buf();
    write_test_plist(&app_dir, "2025.3");

    let result = is_current_version("DataGrip", "2025.3", &[app_dir], &[]);
    assert!(result, "plist 版本匹配应返回 true(保留)");
}

/// plist 主.次匹配:目录 "2026.2" 匹配 Info.plist "2026.2.0.1" -> true(当前版)
/// 回归测试:修复 bug where 当前版被误判为旧版(补丁号差异导致字符串不等)
#[test]
fn version_plist_major_minor_match() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app_dir = tmp.path().to_path_buf();
    write_test_plist(&app_dir, "2026.2.0.1"); // Info.plist 含补丁号

    let result = is_current_version("IntelliJIdea", "2026.2", &[app_dir], &[]);
    assert!(result, "主.次匹配(2026.2 vs 2026.2.0.1)应返回 true(当前版,保留)");
}

/// plist 不匹配(旧版) -> false
#[test]
fn version_plist_no_match() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app_dir = tmp.path().to_path_buf();
    write_test_plist(&app_dir, "2026.1"); // 安装的是 2026.1

    let result = is_current_version("DataGrip", "2025.3", &[app_dir], &[]);
    assert!(!result, "plist 不匹配(2025.3 vs 2026.1)应返回 false(旧版,可清理)");
}

/// 多源:plist 不匹配但 keep_versions 匹配 -> true(任一源即保留)
#[test]
fn version_any_source_match() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app_dir = tmp.path().to_path_buf();
    write_test_plist(&app_dir, "2026.1"); // plist 说当前是 2026.1

    let result = is_current_version(
        "DataGrip",
        "2025.3",
        &[app_dir],
        &["2025.3".to_string()],
    );
    assert!(result, "keep_versions 匹配应优先返回 true,即使 plist 不匹配");
}

/// 无 app_dirs(应用未安装) + 不在 keep_versions -> false
#[test]
fn version_no_app_dirs_not_in_keep() {
    let result = is_current_version("DataGrip", "2025.3", &[], &["2026.1".to_string()]);
    assert!(!result, "无源声称当前应返回 false");
}

// ===========================================================================
// Rule 序列化 round-trip(JSON)
// ===========================================================================

#[test]
fn rule_json_roundtrip_full() {
    let rule = Rule {
        id: "jetbrains_old_versions".to_string(),
        tool: "jetbrains".to_string(),
        tier: Tier::Safe,
        allowed_roots: vec![
            PathBuf::from("/Users/test/Library/Caches/JetBrains"),
            PathBuf::from("/Users/test/Library/Logs/JetBrains"),
        ],
        target: TargetSpec::Glob {
            pattern: "*/DataGrip*".to_string(),
        },
        retention: Retention::KeepLatest { n: 1 },
        process_guard: Some(ProcessGuard::LockFile {
            path: PathBuf::from("/Users/test/Library/Caches/JetBrains/.lock"),
        }),
        reversible: true,
        rebuild_cost_secs: None,
    };

    let json = serde_json::to_string_pretty(&rule).unwrap();
    let back: Rule = serde_json::from_str(&json).unwrap();

    assert_eq!(back.id, rule.id);
    assert_eq!(back.tool, rule.tool);
    assert_eq!(back.tier, rule.tier);
    assert_eq!(back.allowed_roots, rule.allowed_roots);
    assert_eq!(back.target, rule.target);
    assert_eq!(back.retention, rule.retention);
    assert_eq!(back.process_guard, rule.process_guard);
    assert_eq!(back.reversible, rule.reversible);
    assert_eq!(back.rebuild_cost_secs, rule.rebuild_cost_secs);
}

/// 最小 Rule:省略可选字段时 serde 默认值正确。
#[test]
fn rule_json_minimal_defaults() {
    let json = r#"{
        "id": "codex_logs",
        "tool": "codex",
        "tier": "safe",
        "allowed_roots": ["/Users/test/.codex"],
        "target": {"kind": "path", "path": "/Users/test/.codex/logs_2.sqlite"},
        "retention": {"kind": "all"}
    }"#;

    let rule: Rule = serde_json::from_str(json).unwrap();
    assert_eq!(rule.id, "codex_logs");
    assert_eq!(rule.tier, Tier::Safe);
    // 默认值
    assert!(rule.reversible, "reversible 默认应为 true");
    assert_eq!(rule.process_guard, None, "process_guard 默认应为 None");
    assert_eq!(rule.rebuild_cost_secs, None, "rebuild_cost_secs 默认应为 None");
}

// ===========================================================================
// Rule 序列化 round-trip(TOML,模拟 config.toml 规则定义)
// ===========================================================================

#[test]
fn rule_toml_roundtrip() {
    let toml_str = r#"
id = "jetbrains_old_versions"
tool = "jetbrains"
tier = "safe"
allowed_roots = ["/Users/test/Library/Caches/JetBrains"]
reversible = true

[target]
kind = "glob"
pattern = "*/DataGrip*"

[retention]
kind = "keep_latest"
n = 1
"#;

    let rule: Rule = toml::from_str(toml_str).unwrap();
    assert_eq!(rule.id, "jetbrains_old_versions");
    assert_eq!(rule.tool, "jetbrains");
    assert_eq!(rule.tier, Tier::Safe);
    assert_eq!(
        rule.allowed_roots,
        vec![PathBuf::from("/Users/test/Library/Caches/JetBrains")]
    );
    assert_eq!(
        rule.target,
        TargetSpec::Glob {
            pattern: "*/DataGrip*".to_string()
        }
    );
    assert_eq!(rule.retention, Retention::KeepLatest { n: 1 });
    assert!(rule.reversible);
    assert_eq!(rule.process_guard, None);
    assert_eq!(rule.rebuild_cost_secs, None);
}

#[test]
fn rule_toml_regenerable_with_rebuild_cost() {
    let toml_str = r#"
id = "npm_cache"
tool = "generic"
tier = "regenerable"
allowed_roots = ["/Users/test/.npm"]
rebuild_cost_secs = 300

[target]
kind = "path"
path = "/Users/test/.npm"

[retention]
kind = "all"
"#;

    let rule: Rule = toml::from_str(toml_str).unwrap();
    assert_eq!(rule.tier, Tier::Regenerable);
    assert_eq!(rule.rebuild_cost_secs, Some(300));
    assert_eq!(rule.rebuild_cost(), Some(std::time::Duration::from_secs(300)));
    assert!(rule.validate().is_ok());
}

#[test]
fn rule_toml_with_process_guard() {
    let toml_str = r#"
id = "codex_sqlite"
tool = "codex"
tier = "safe"
allowed_roots = ["/Users/test/.codex"]

[target]
kind = "path"
path = "/Users/test/.codex/logs_2.sqlite"

[retention]
kind = "all"

[process_guard]
kind = "lock_file"
path = "/Users/test/.codex/.lock"
"#;

    let rule: Rule = toml::from_str(toml_str).unwrap();
    assert_eq!(
        rule.process_guard,
        Some(ProcessGuard::LockFile {
            path: PathBuf::from("/Users/test/.codex/.lock")
        })
    );
}

// ===========================================================================
// Rule validate
// ===========================================================================

#[test]
fn rule_validate_empty_roots_rejected() {
    let rule = Rule {
        id: "bad_rule".to_string(),
        tool: "test".to_string(),
        tier: Tier::Safe,
        allowed_roots: vec![],
        target: TargetSpec::Glob {
            pattern: "*".to_string(),
        },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    assert!(matches!(
        rule.validate(),
        Err(RuleError::EmptyAllowedRoots)
    ));
}

#[test]
fn rule_validate_regenerable_missing_rebuild_cost() {
    let rule = Rule {
        id: "npm".to_string(),
        tool: "generic".to_string(),
        tier: Tier::Regenerable,
        allowed_roots: vec![PathBuf::from("/Users/test/.npm")],
        target: TargetSpec::Path {
            path: PathBuf::from("/Users/test/.npm"),
        },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None, // 缺失!
    };
    assert!(matches!(
        rule.validate(),
        Err(RuleError::MissingRebuildCost { .. })
    ));
}

#[test]
fn rule_validate_safe_without_rebuild_cost_ok() {
    let rule = Rule {
        id: "logs".to_string(),
        tool: "codex".to_string(),
        tier: Tier::Safe,
        allowed_roots: vec![PathBuf::from("/Users/test/.codex")],
        target: TargetSpec::Path {
            path: PathBuf::from("/Users/test/.codex/logs"),
        },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    assert!(rule.validate().is_ok());
}
