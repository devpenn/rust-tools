//! 符号链接过滤回归测试。
//!
//! 修复 bug:omc 用符号链接做版本别名(4.15.1->4.15.6),KeepLatest 在 validate 前
//! 对符号链接排序,误保留符号链接、清真实目录 4.15.6。修复后 resolve_targets 过滤符号链接。

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::symlink;

use dev_cleaner::core::path_guardian::PathGuardian;
use dev_cleaner::core::rule::{Retention, Rule, TargetSpec};
use dev_cleaner::core::tier::Tier;
use dev_cleaner::engine::run_scan_with;

#[test]
fn keep_latest_ignores_symlinks_keeps_real_dir() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("oh-my-claudecode");
    // 真实目录(当前版本)
    fs::create_dir_all(root.join("4.15.6")).unwrap();
    fs::write(root.join("4.15.6").join("file.bin"), vec![0u8; 1024]).unwrap();
    // 符号链接别名(指向 4.15.6)
    symlink("4.15.6", root.join("4.15.1")).unwrap();
    symlink("4.15.6", root.join("4.15.5")).unwrap();

    let rule = Rule {
        id: "omc_old_versions".into(),
        tool: "omc".into(),
        tier: Tier::Safe,
        allowed_roots: vec![root.clone()],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::KeepLatest { n: 1 },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    let guardian = PathGuardian::new(vec![root]).unwrap();
    let scan = run_scan_with(&[rule], &guardian, None, &[]).unwrap();

    // 唯一真实目录 4.15.6 应被 KeepLatest(1) 保留;符号链接被过滤(不进候选)
    assert!(
        scan.candidates.is_empty(),
        "唯一真实版本应保留,不应扫出;实际: {:?}",
        scan.candidates
    );
}

#[test]
fn keep_latest_cleans_old_real_dirs() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("oh-my-claudecode");
    // 两个真实版本目录
    fs::create_dir_all(root.join("4.15.5")).unwrap();
    fs::write(root.join("4.15.5").join("file"), "old").unwrap();
    fs::create_dir_all(root.join("4.15.6")).unwrap();
    fs::write(root.join("4.15.6").join("file"), "new").unwrap();

    let rule = Rule {
        id: "omc_old_versions".into(),
        tool: "omc".into(),
        tier: Tier::Safe,
        allowed_roots: vec![root.clone()],
        target: TargetSpec::Glob { pattern: "*".into() },
        retention: Retention::KeepLatest { n: 1 },
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    let guardian = PathGuardian::new(vec![root]).unwrap();
    let scan = run_scan_with(&[rule], &guardian, None, &[]).unwrap();

    // 两个真实目录,KeepLatest(1) 保留最新 1,清另 1
    assert_eq!(scan.candidates.len(), 1, "应清 1 个旧版本");
}
