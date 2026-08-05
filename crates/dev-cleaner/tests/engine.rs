//! 引擎 e2e 测试:scan / clean + 安全拒绝 + 幂等。
//!
//! 用 tempfile 构造假目录树,注入 Rule,不依赖真实 BaseDirs。
//! PLAN §10 e2e:完整 scan -> clean 流程,断言只删预期文件。
//! trash::delete 真移到系统废纸篓,测试用 tempfile 小文件,验证原位不存在。

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use dev_cleaner::core::path_guardian::PathGuardian;
use dev_cleaner::core::rule::{ProcessGuard, Retention, Rule, TargetSpec};
use dev_cleaner::core::tier::Tier;
use dev_cleaner::engine::{
    compute_size, run_clean, run_scan, run_scan_with, tier_str,
};

/// 辅助:写一个有内容的假文件。
fn write_file(dir: &std::path::Path, name: &str, content: &[u8]) -> PathBuf {
    let p = dir.join(name);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut f = fs::File::create(&p).unwrap();
    f.write_all(content).unwrap();
    p
}

/// 辅助:构造一个指向 tempdir 的 Rule。
fn make_rule(
    id: &str,
    root: &std::path::Path,
    target: TargetSpec,
    retention: Retention,
    process_guard: Option<ProcessGuard>,
) -> Rule {
    Rule {
        id: id.into(),
        tool: "test_tool".into(),
        tier: Tier::Safe,
        allowed_roots: vec![root.to_path_buf()],
        target,
        retention,
        process_guard,
        reversible: true,
        rebuild_cost_secs: None,
    }
}

// ─────────────────────────── e2e scan ───────────────────────────

#[test]
fn e2e_scan_counts_size_and_candidates() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // 建假目录树
    write_file(root, "old_cache/file1.bin", &vec![0u8; 1024]);
    write_file(root, "old_cache/file2.bin", &vec![0u8; 2048]);
    write_file(root, "keep.txt", b"hello");

    let rule = make_rule(
        "test_scan",
        root,
        TargetSpec::Glob { pattern: "*".into() },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let result = run_scan(&[rule], &guardian, None).unwrap();

    // 候选应包含 old_cache(目录)和 keep.txt
    assert!(result.candidates.len() >= 2, "候选数应 >= 2, 实际 {}", result.candidates.len());
    assert!(result.summary.total_size > 0);
}

#[test]
fn e2e_scan_jetbrains_old_versions_identifies_old() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    // 建假 JetBrains 多版本目录
    write_file(root, "DataGrip2025.3/index.dat", &vec![0u8; 100]);
    write_file(root, "DataGrip2026.1/index.dat", &vec![0u8; 200]);

    let rule = make_rule(
        "jetbrains_old_versions",
        root,
        TargetSpec::Glob { pattern: "*".into() },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    // 注入空 app_dirs:无已安装 app,is_current_version 只依赖 keep_versions(空)
    // -> 所有版本都不是"当前版" -> 全部为旧版候选
    let result = run_scan_with(&[rule], &guardian, None, &[]).unwrap();

    // 两个版本都应被识别为旧版候选(无对应 app + 无白名单)
    let has_2025 = result
        .candidates
        .iter()
        .any(|c| c.path.to_string_lossy().contains("2025.3"));
    assert!(has_2025, "应识别 2025.3 为旧版候选, 候选: {:?}", result.candidates);

    let has_2026 = result
        .candidates
        .iter()
        .any(|c| c.path.to_string_lossy().contains("2026.1"));
    assert!(has_2026, "无 app 时 2026.1 也应识别为旧版候选");
}

// ─────────────────────────── e2e clean ───────────────────────────

#[test]
fn e2e_clean_trashes_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let target_file = write_file(root, "target.bin", &vec![0u8; 512]);

    let rule = make_rule(
        "test_clean",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();

    let stats = run_clean(&[rule], &guardian, None, false).unwrap();

    assert_eq!(stats.cleaned, 1, "应清理 1 项");
    assert!(!target_file.exists(), "原文件应被移到废纸篓");
}

#[test]
fn e2e_clean_directory_trashes_whole_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let dir_to_clean = root.join("old_cache");
    write_file(root, "old_cache/file1.bin", &vec![0u8; 100]);
    write_file(root, "old_cache/file2.bin", &vec![0u8; 200]);

    let rule = make_rule(
        "test_clean_dir",
        root,
        TargetSpec::Glob { pattern: "*".into() },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();

    let stats = run_clean(&[rule], &guardian, None, false).unwrap();

    assert!(stats.cleaned >= 1, "应清理至少 1 项");
    assert!(!dir_to_clean.exists(), "原目录应被移到废纸篓");
}

// ─────────────────────────── e2e 幂等 ───────────────────────────

#[test]
fn e2e_idempotent_second_clean_reports_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let target_file = write_file(root, "once.bin", &vec![0u8; 64]);

    let rule = make_rule(
        "test_idempotent",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();

    // 第一次 clean
    let stats1 = run_clean(&[rule.clone()], &guardian, None, false).unwrap();
    assert_eq!(stats1.cleaned, 1);

    // 第二次 clean(文件已不在)
    let stats2 = run_clean(&[rule], &guardian, None, false).unwrap();
    assert_eq!(stats2.cleaned, 0, "第二次应清理 0 项(文件已不在)");
}

// ─────────────────────────── 安全拒绝 ───────────────────────────

#[test]
fn e2e_safe_reject_outside_allowed_roots() {
    let tmp1 = tempfile::tempdir().unwrap();
    let tmp2 = tempfile::tempdir().unwrap();
    let root = tmp1.path();
    let outside = tmp2.path();

    // target 在 outside,但 allowed_roots 是 root
    let outside_file = write_file(outside, "outside.bin", b"data");

    let rule = make_rule(
        "test_reject",
        root,
        TargetSpec::Path {
            path: outside_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let result = run_scan(&[rule], &guardian, None).unwrap();

    // 应被拒绝(rejected > 0,无候选)
    assert_eq!(result.candidates.len(), 0, "无候选通过校验");
    assert!(result.summary.rejected > 0, "应有安全拒绝计数");
}

// ─────────────────────────── process_guard ───────────────────────────

#[test]
fn e2e_process_name_not_running_proceeds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let target_file = write_file(root, "guarded.bin", &vec![0u8; 32]);

    // 进程名肯定不存在 -> 不跳过,正常执行
    let rule = make_rule(
        "test_guard_absent",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        Some(ProcessGuard::ProcessName {
            name: "definitely_not_running_xyz_12345".into(),
        }),
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();

    let stats = run_clean(&[rule], &guardian, None, false).unwrap();
    assert_eq!(stats.cleaned, 1, "进程不存在时应正常清理");
    assert!(!target_file.exists());
}

#[test]
fn e2e_lock_file_held_skips() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let lock_file = root.join(".guard.lock");
    fs::write(&lock_file, b"").unwrap();

    let target_file = write_file(root, "locked_target.bin", &vec![0u8; 16]);

    // 用另一个 File 持锁,模拟进程运行中
    use fs2::FileExt;
    let holder = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_file)
        .unwrap();
    holder.lock_exclusive().unwrap();

    let rule = make_rule(
        "test_lock_held",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        Some(ProcessGuard::LockFile {
            path: lock_file.clone(),
        }),
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let result = run_scan(&[rule], &guardian, None).unwrap();

    // 应跳过(skipped > 0,无候选)
    assert_eq!(result.candidates.len(), 0, "持锁时应无候选");
    assert!(result.summary.skipped > 0, "应有跳过计数");

    // 原文件仍在
    assert!(target_file.exists(), "持锁时不应删原文件");

    // 释放锁
    let _ = holder.unlock();
}

// ─────────────────────────── tier 过滤 ───────────────────────────

#[test]
fn e2e_tier_filter_only_scans_matching_tier() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let safe_root = root.join("safe_dir");
    let regen_root = root.join("regen_dir");
    fs::create_dir_all(&safe_root).unwrap();
    fs::create_dir_all(&regen_root).unwrap();

    write_file(&safe_root, "target.bin", &vec![0u8; 10]);
    write_file(&regen_root, "target.bin", &vec![0u8; 20]);

    let mut safe_rule = make_rule(
        "safe_rule",
        &safe_root,
        TargetSpec::Glob { pattern: "*".into() },
        Retention::All,
        None,
    );
    safe_rule.tier = Tier::Safe;

    let mut regen_rule = make_rule(
        "regen_rule",
        &regen_root,
        TargetSpec::Glob { pattern: "*".into() },
        Retention::All,
        None,
    );
    regen_rule.tier = Tier::Regenerable;
    regen_rule.rebuild_cost_secs = Some(60);

    let guardian = PathGuardian::new(vec![safe_root.clone(), regen_root.clone()]).unwrap();

    // 只扫 Safe
    let result = run_scan(&[safe_rule.clone(), regen_rule.clone()], &guardian, Some(Tier::Safe)).unwrap();
    assert!(result.candidates.iter().all(|c| c.tier == "safe"));
    assert!(result.candidates.iter().any(|c| c.rule_id == "safe_rule"));

    // 只扫 Regenerable
    let result2 = run_scan(&[safe_rule, regen_rule], &guardian, Some(Tier::Regenerable)).unwrap();
    assert!(result2.candidates.iter().all(|c| c.tier == "regenerable"));
    assert!(result2.candidates.iter().any(|c| c.rule_id == "regen_rule"));
}

// ─────────────────────────── Discovery tier 不删 ───────────────────────────

#[test]
fn e2e_discovery_tier_deletes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();

    let target_file = write_file(root, "discovery.bin", &vec![0u8; 8]);

    let mut rule = make_rule(
        "discovery_rule",
        root,
        TargetSpec::Path { path: target_file.clone() },
        Retention::All,
        None,
    );
    rule.tier = Tier::Discovery;

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();

    // scan:Discovery 仍统计候选
    let scan = run_scan(&[rule.clone()], &guardian, None).unwrap();
    assert!(scan.candidates.iter().any(|c| c.rule_id == "discovery_rule"));

    // 但 scan 不删,验证文件仍在
    assert!(target_file.exists(), "scan 不应删除文件");

    // clean:Discovery tier 不参与 clean(Tier::deletes()==false 被过滤)
    let stats = run_clean(&[rule], &guardian, None, false).unwrap();
    assert_eq!(stats.cleaned, 0, "Discovery tier 不应清理任何项");
    assert!(target_file.exists(), "Discovery tier 文件应仍在");
}

// ─────────────────────────── compute_size 单元 ───────────────────────────

#[test]
fn compute_size_file_returns_len() {
    let tmp = tempfile::tempdir().unwrap();
    let p = write_file(tmp.path(), "f.bin", &vec![0u8; 1234]);
    assert_eq!(compute_size(&p), 1234);
}

#[test]
fn compute_size_dir_sums_recursively() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write_file(root, "d/a.bin", &vec![0u8; 100]);
    write_file(root, "d/b.bin", &vec![0u8; 200]);
    write_file(root, "d/sub/c.bin", &vec![0u8; 300]);
    assert_eq!(compute_size(&root.join("d")), 600);
}

// ─────────────────────────── tier_str ───────────────────────────

#[test]
fn tier_str_mapping() {
    assert_eq!(tier_str(Tier::Safe), "safe");
    assert_eq!(tier_str(Tier::Regenerable), "regenerable");
    assert_eq!(tier_str(Tier::Discovery), "discovery");
}
