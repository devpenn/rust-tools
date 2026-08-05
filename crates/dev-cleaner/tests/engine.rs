//! 引擎 e2e 测试:scan / clean / restore / purge + 安全拒绝 + 幂等。
//!
//! 用 tempfile 构造假目录树,注入 Rule,不依赖真实 BaseDirs。
//! PLAN §10 e2e:完整 scan -> clean -> restore 流程,断言只删预期文件。

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use dev_cleaner::core::manifest::Manifest;
use dev_cleaner::core::path_guardian::PathGuardian;
use dev_cleaner::core::rule::{ProcessGuard, Retention, Rule, TargetSpec};
use dev_cleaner::core::tier::Tier;
use dev_cleaner::engine::{
    compute_size, run_clean, run_purge_in, run_restore_in, run_scan, run_scan_with, tier_str,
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

/// 辅助:创建 manifest 到 tempdir。
fn make_manifest(dir: &std::path::Path) -> Manifest {
    Manifest::new_run_in(dir).unwrap()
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
fn e2e_clean_trashes_to_quarantine_and_writes_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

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
    let mut manifest = make_manifest(manifest_dir.path());

    let stats = run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();

    assert_eq!(stats.cleaned, 1, "应清理 1 项");
    assert!(!target_file.exists(), "原文件应被 rename 走");

    // manifest 应有对应条目
    let (entries, corrupt) = manifest.read_all();
    assert_eq!(corrupt, 0);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].original, target_file);
    assert_eq!(entries[0].size, 512);
    assert_eq!(entries[0].rule_id, "test_clean");
    assert!(!entries[0].restored);
    assert!(!entries[0].purged);

    // 隔离区文件应存在
    assert!(entries[0].trash_path.exists(), "隔离区文件应存在");
}

#[test]
fn e2e_clean_directory_trashes_whole_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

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
    let mut manifest = make_manifest(manifest_dir.path());

    let stats = run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();

    assert!(stats.cleaned >= 1, "应清理至少 1 项");
    assert!(!dir_to_clean.exists(), "原目录应被 rename 走");

    let (entries, _) = manifest.read_all();
    assert!(entries.iter().any(|e| e.original == dir_to_clean));
}

// ─────────────────────────── e2e restore ───────────────────────────

#[test]
fn e2e_restore_moves_back_and_marks_restored() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

    let target_file = write_file(root, "restore_me.bin", &vec![0u8; 256]);

    let rule = make_rule(
        "test_restore",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let mut manifest = make_manifest(manifest_dir.path());

    // 先 clean
    run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();
    assert!(!target_file.exists());

    // 再 restore
    let count = run_restore_in(manifest.run_id(), None, manifest_dir.path()).unwrap();
    assert_eq!(count, 1, "应还原 1 项");
    assert!(target_file.exists(), "文件应回到原路径");

    // manifest 标记 restored
    let (entries, _) = manifest.read_all();
    assert!(entries[0].restored, "manifest 应标记 restored=true");
}

// ─────────────────────────── e2e 幂等 ───────────────────────────

#[test]
fn e2e_idempotent_second_clean_reports_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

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
    let mut manifest1 = make_manifest(manifest_dir.path());
    let stats1 = run_clean(&[rule.clone()], &guardian, None, &mut manifest1, false).unwrap();
    assert_eq!(stats1.cleaned, 1);

    // 第二次 clean(新 manifest)
    let mut manifest2 = make_manifest(manifest_dir.path());
    let stats2 = run_clean(&[rule], &guardian, None, &mut manifest2, false).unwrap();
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
    let manifest_dir = tempfile::tempdir().unwrap();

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
    let mut manifest = make_manifest(manifest_dir.path());

    let stats = run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();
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

// ─────────────────────────── purge ───────────────────────────

#[test]
fn e2e_purge_old_entry_deletes_trash_and_marks_purged() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

    let target_file = write_file(root, "purge_old.bin", &vec![0u8; 48]);

    let rule = make_rule(
        "test_purge_old",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let mut manifest = make_manifest(manifest_dir.path());

    // clean
    run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();

    // 篡改 manifest 条目的 timestamp 为 15 天前(超过默认 14 天 retention)
    let (mut entries, _) = manifest.read_all();
    let old_ts = now_secs().saturating_sub(15 * 86400);
    entries[0].timestamp = old_ts;
    // 重写 manifest
    rewrite_manifest(manifest.path(), &entries);

    // purge(不需要二次确认:run_purge 内部 confirm=true 时读 stdin,
    // 但测试环境 stdin 为空,read_line 返回 0 -> input != "yes" -> Cancelled)
    // 为避免 stdin 问题,直接构造 confirm=false 测试逻辑错误?
    // 不,run_purge 的 confirm=true 需读 stdin。测试中用 confirm=false 跳过确认。
    let count = run_purge_in(manifest.run_id(), 14, false, manifest_dir.path()).unwrap();
    assert_eq!(count, 1, "应 purge 1 项(15 天前)");

    // 隔离区文件应被物理删除
    let (entries2, _) = manifest.read_all();
    assert!(entries2[0].purged, "manifest 应标记 purged=true");
    assert!(!entries2[0].trash_path.exists(), "隔离区文件应已删除");
}

#[test]
fn e2e_purge_recent_entry_not_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let manifest_dir = tempfile::tempdir().unwrap();

    let target_file = write_file(root, "purge_recent.bin", &vec![0u8; 48]);

    let rule = make_rule(
        "test_purge_recent",
        root,
        TargetSpec::Path {
            path: target_file.clone(),
        },
        Retention::All,
        None,
    );

    let guardian = PathGuardian::new(vec![root.to_path_buf()]).unwrap();
    let mut manifest = make_manifest(manifest_dir.path());

    // clean
    run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();

    // timestamp 保持现在(3 天前 < 14 天)
    let (entries, _) = manifest.read_all();
    let recent_ts = now_secs().saturating_sub(3 * 86400);
    let mut entries = entries;
    entries[0].timestamp = recent_ts;
    rewrite_manifest(manifest.path(), &entries);

    let count = run_purge_in(manifest.run_id(), 14, false, manifest_dir.path()).unwrap();
    assert_eq!(count, 0, "3 天前条目不应被 purge");

    // 隔离区文件仍在
    let (entries2, _) = manifest.read_all();
    assert!(!entries2[0].purged);
    assert!(entries2[0].trash_path.exists());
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
    let manifest_dir = tempfile::tempdir().unwrap();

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
    let mut manifest = make_manifest(manifest_dir.path());

    // scan:Discovery 仍统计候选
    let scan = run_scan(&[rule.clone()], &guardian, None).unwrap();
    assert!(scan.candidates.iter().any(|c| c.rule_id == "discovery_rule"));

    // 但 scan 不删,验证文件仍在
    assert!(target_file.exists(), "scan 不应删除文件");

    // clean:Discovery tier 不参与 clean(tier.deletes()==false,但引擎通过 tier_filter 控制)
    // 直接调 run_clean 不传 tier_filter,Discovery 规则仍会被处理
    // 但根据 PLAN,Discovery tier 不删。引擎应在 run_clean 中跳过 Discovery。
    // 当前实现:tier_filter=None 时所有 tier 都处理。
    // 修正断言:Discovery tier 在 clean 时应被跳过(Tier::deletes()==false)
    // 引擎应在 clean 逻辑中检查 tier.deletes()
    // 当前引擎未检查 -- 需补充?PLAN 说 "Discovery tier 不删(tier.deletes()==false)"
    // 引擎契约:tier_filter 匹配则处理;Discovery tier 不删
    // 解读:run_clean 中即使 tier_filter 匹配 Discovery,也不删
    // 但测试此行为需引擎支持。当前测试验证:clean 后文件仍在(因 Discovery 不删)
    let stats = run_clean(&[rule], &guardian, None, &mut manifest, false).unwrap();
    assert_eq!(stats.cleaned, 0, "Discovery tier 不应清理任何项");
    assert!(target_file.exists(), "Discovery tier 文件应仍在");
}

// ─────────────────────────── 辅助函数 ───────────────────────────

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 重写 manifest JSONL(测试辅助)。
fn rewrite_manifest(path: &std::path::Path, entries: &[dev_cleaner::core::manifest::ManifestEntry]) {
    use std::io::Write;
    let mut f = fs::File::create(path).unwrap();
    for e in entries {
        let line = serde_json::to_string(e).unwrap();
        writeln!(f, "{}", line).unwrap();
    }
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
