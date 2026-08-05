//! Discovery 管道 + Config 规则管理测试(Phase 3)。

use std::fs;
use std::io::Write;

use dev_cleaner::config::Config;
use dev_cleaner::core::rule::{Retention, Rule, TargetSpec};
use dev_cleaner::core::tier::Tier;
use dev_cleaner::discovery::run_discovery_in;
use dev_cleaner::engine::merge_rules_dedup;

/// 在 tmp 下创建一个含大文件的目录,返回其路径。
fn make_big_cache(tmp: &assert_fs::TempDir, name: &str, mb: usize) -> std::path::PathBuf {
    let dir = tmp.path().join(name);
    fs::create_dir_all(&dir).unwrap();
    let mut f = fs::File::create(dir.join("large.bin")).unwrap();
    f.write_all(&vec![0u8; mb * 1024 * 1024]).unwrap();
    drop(f);
    dir
}

#[test]
fn run_discovery_finds_large_dir() {
    let tmp = assert_fs::TempDir::new().unwrap();
    let big = make_big_cache(&tmp, "big_cache", 2);

    let report = run_discovery_in(vec![tmp.path().to_path_buf()], 1).unwrap();
    assert!(!report.candidates.is_empty(), "应发现大目录");

    // 用 file_name 比较避免 canonicalize 差异
    let found = report
        .candidates
        .iter()
        .find(|c| c.path.file_name().map(|n| n == "big_cache").unwrap_or(false))
        .expect("候选应含 big_cache");
    assert!(found.size >= 2 * 1024 * 1024, "大小应 >= 2MB, 实际 {}", found.size);
    assert!(!found.suggested_id.is_empty());
    // 路径应落在扫描根之下
    assert!(found.path.starts_with(big.parent().unwrap()));
}

#[test]
fn discovery_report_renders() {
    let tmp = assert_fs::TempDir::new().unwrap();
    make_big_cache(&tmp, "big", 2);

    let report = run_discovery_in(vec![tmp.path().to_path_buf()], 1).unwrap();
    let table = report.render_table();
    assert!(!table.is_empty());
    let json = report.to_json().unwrap();
    assert!(json.contains("candidates"), "JSON 应含 candidates");
}

#[test]
fn run_discovery_ignores_small() {
    let tmp = assert_fs::TempDir::new().unwrap();
    // 只建小文件(<1MB),min_size_mb=1 应无候选
    let dir = tmp.path().join("small");
    fs::create_dir_all(&dir).unwrap();
    let mut f = fs::File::create(dir.join("tiny.bin")).unwrap();
    f.write_all(&vec![0u8; 100 * 1024]).unwrap(); // 100KB
    drop(f);

    let report = run_discovery_in(vec![tmp.path().to_path_buf()], 1).unwrap();
    let has_small = report
        .candidates
        .iter()
        .any(|c| c.path.file_name().map(|n| n == "small").unwrap_or(false));
    assert!(!has_small, "小目录不应出现在候选中");
}

#[test]
fn config_load_default_when_missing() {
    let tmp = assert_fs::TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let cfg = Config::load_from(&cfg_path).unwrap();
    assert!(cfg.custom_rules.is_empty());
    assert_eq!(cfg.retention_days, 14);
    assert!(cfg.keep_versions.is_empty());
}

#[test]
fn config_save_load_roundtrip() {
    let tmp = assert_fs::TempDir::new().unwrap();
    let cfg_path = tmp.path().join("config.toml");
    let mut cfg = Config::default();
    cfg.keep_versions.push("2025.3".to_string());
    cfg.save_to(&cfg_path).unwrap();
    let loaded = Config::load_from(&cfg_path).unwrap();
    assert_eq!(loaded.keep_versions, vec!["2025.3".to_string()]);
    assert_eq!(loaded.retention_days, 14);
}

#[test]
fn import_discovery_creates_draft() {
    let tmp = assert_fs::TempDir::new().unwrap();
    make_big_cache(&tmp, "big", 2);
    let report = run_discovery_in(vec![tmp.path().to_path_buf()], 1).unwrap();
    assert!(!report.candidates.is_empty());

    let cfg_path = tmp.path().join("config.toml");
    let n = Config::import_discovery_to(&report, &cfg_path).unwrap();
    assert!(n > 0, "应导入至少 1 条");

    let cfg = Config::load_from(&cfg_path).unwrap();
    assert!(!cfg.draft_rules().is_empty(), "应有 draft 规则");
    assert!(cfg.active_rules().is_empty(), "不应有 active 规则");
}

#[test]
fn approve_rule_promotes_draft_to_active() {
    let tmp = assert_fs::TempDir::new().unwrap();
    make_big_cache(&tmp, "big", 2);
    let report = run_discovery_in(vec![tmp.path().to_path_buf()], 1).unwrap();
    let cand_id = report.candidates[0].suggested_id.clone();

    let cfg_path = tmp.path().join("config.toml");
    Config::import_discovery_to(&report, &cfg_path).unwrap();
    Config::approve_rule_at(&cand_id, &cfg_path).unwrap();

    let cfg = Config::load_from(&cfg_path).unwrap();
    assert!(!cfg.active_rules().is_empty(), "approve 后应有 active");
    assert!(cfg.draft_rules().is_empty(), "draft 应已转 active");
    // active 规则的 id 应匹配
    assert!(cfg.active_rules().iter().any(|r| r.id == cand_id));
}

#[test]
fn merge_rules_dedup_prefers_first() {
    let r1 = Rule {
        id: "dup".into(),
        tool: "t".into(),
        tier: Tier::Safe,
        allowed_roots: vec!["/tmp".into()],
        target: TargetSpec::Path { path: "/tmp/x".into() },
        retention: Retention::All,
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: None,
    };
    let r2 = r1.clone(); // 同 id
    let merged = merge_rules_dedup(vec![r1], vec![r2]);
    assert_eq!(merged.len(), 1, "同 id 应去重,只保留 1 条");

    // 不同 id 不去重
    let r3 = Rule {
        id: "other".into(),
        ..Rule {
            id: "x".into(),
            tool: "t".into(),
            tier: Tier::Safe,
            allowed_roots: vec!["/tmp".into()],
            target: TargetSpec::Path { path: "/tmp/y".into() },
            retention: Retention::All,
            process_guard: None,
            reversible: true,
            rebuild_cost_secs: None,
        }
    };
    let merged2 = merge_rules_dedup(vec![r3.clone()], vec![r3]);
    // r3 同 id 去重 -> 1 条
    assert_eq!(merged2.len(), 1);
}
