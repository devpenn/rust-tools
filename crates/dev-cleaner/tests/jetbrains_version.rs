//! JetBrains 版本解析回归测试。
//!
//! 修复 bug:版本号含 "."(如 2025.3),旧解析从尾部找非数字时在 "." 处分割,
//! version 错误变成 "3"。修复后从左找首个数字,version="2025.3"。
//! 此测试验证 old_versions 只删旧版、跳过当前版(版本解析 + is_current_version)。

use std::fs;
use std::path::PathBuf;

use dev_cleaner::core::path_guardian::PathGuardian;
use dev_cleaner::core::rule::{Retention, Rule, TargetSpec};
use dev_cleaner::core::tier::Tier;
use dev_cleaner::engine::run_scan_with;

/// 在 app_dir 下写 Contents/Info.plist(指定版本号)。
fn write_plist(app_dir: &PathBuf, version: &str) {
    let contents = app_dir.join("Contents");
    fs::create_dir_all(&contents).unwrap();
    let plist_path = contents.join("Info.plist");
    let mut dict = plist::Dictionary::new();
    dict.insert(
        "CFBundleShortVersionString".to_string(),
        plist::Value::String(version.to_string()),
    );
    plist::Value::Dictionary(dict)
        .to_file_xml(&plist_path)
        .unwrap();
}

#[test]
fn old_versions_skips_current_keeps_old() {
    let tmp = tempfile::TempDir::new().unwrap();
    let cache_root = tmp.path().join("JetBrains");
    // 三个版本目录:2025.3(旧)、2026.1(旧)、2026.2(当前)
    for v in ["IntelliJIdea2025.3", "IntelliJIdea2026.1", "IntelliJIdea2026.2"] {
        let d = cache_root.join(v);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("file.bin"), vec![0u8; 1024]).unwrap();
    }

    // 假 app_dir:当前版 2026.2(Info.plist 含补丁号)
    let app_dir = tmp.path().join("IntelliJ IDEA.app");
    write_plist(&app_dir, "2026.2.0.1");

    let rule = Rule {
        id: "jetbrains_old_versions".into(),
        tool: "jetbrains".into(),
        tier: Tier::Safe,
        allowed_roots: vec![cache_root.clone()],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    let guardian = PathGuardian::new(vec![cache_root]).unwrap();
    let scan = run_scan_with(&[rule], &guardian, None, &[app_dir]).unwrap();

    let names: Vec<String> = scan
        .candidates
        .iter()
        .map(|c| c.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();

    assert!(names.contains(&"IntelliJIdea2025.3".to_string()), "旧版 2025.3 应被扫");
    assert!(names.contains(&"IntelliJIdea2026.1".to_string()), "旧版 2026.1 应被扫");
    assert!(!names.contains(&"IntelliJIdea2026.2".to_string()), "当前版 2026.2 不应被扫");
}
