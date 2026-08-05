//! Manifest 读写 + 损坏恢复 + CleanSummary + purge 生命周期 测试。
//!
//! 覆盖 PLAN §10:
//! - R4: purge 生命周期(should_purge 14 天 -> true,3 天 -> false)
//! - R6: manifest 损坏恢复(截断末行,read_all 返回 2 条 + 损坏 1)

use std::fs;
use std::path::{Path, PathBuf};

use dev_cleaner::core::manifest::{should_purge, Manifest, ManifestEntry};
use dev_cleaner::report::manifest::HistoryReport;
use dev_cleaner::report::summary::CleanSummary;
use tempfile::TempDir;

fn make_entry(original: &str, size: u64, tier: &str, tool: &str, timestamp: u64) -> ManifestEntry {
    ManifestEntry {
        original: PathBuf::from(original),
        canonical: PathBuf::from(original),
        size,
        sha256: Some(format!("abc{:040x}", size)),
        trash_path: PathBuf::from(format!("/trash/{}", original)),
        rule_id: format!("{}-rule", tool),
        tool: tool.to_string(),
        tier: tier.to_string(),
        timestamp,
        restored: false,
        purged: false,
    }
}

/// R: Manifest 读写 -- 创建 run,append 3 条,read_all 返回 3 条。
#[test]
fn manifest_append_and_read_all() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b3", 300, "regenerable", "npm", 1000))
        .unwrap();

    let (entries, corrupt) = m.read_all();
    assert_eq!(entries.len(), 3);
    assert_eq!(corrupt, 0);
    assert_eq!(entries[0].size, 100);
    assert_eq!(entries[0].original, Path::new("/a/b1"));
    assert_eq!(entries[2].tier, "regenerable");
    assert_eq!(entries[2].tool, "npm");
}

/// R6: 损坏恢复 -- 写 3 条 + 截断末行,read_all 返回 2 条 + 损坏行数 1。
#[test]
fn manifest_corrupt_recovery_r6() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b3", 300, "safe", "claude", 1000))
        .unwrap();

    // 截断末行:保留前两行完整,第三行只保留前 10 个字符(必定无效 JSON)
    let path = m.path().to_path_buf();
    let content = fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), 3);

    let mut truncated = String::new();
    truncated.push_str(lines[0]);
    truncated.push('\n');
    truncated.push_str(lines[1]);
    truncated.push('\n');
    // 第三行截断 -- 只取前 10 字符,产生无效 JSON
    let prefix_len = 10.min(lines[2].len());
    truncated.push_str(&lines[2][..prefix_len]);
    fs::write(&path, truncated).unwrap();

    let (entries, corrupt) = m.read_all();
    assert_eq!(entries.len(), 2, "应跳过损坏行,只返回 2 条");
    assert_eq!(corrupt, 1, "损坏行数应为 1");
    assert_eq!(entries[0].original, Path::new("/a/b1"));
    assert_eq!(entries[1].original, Path::new("/a/b2"));
}

/// R6: 空文件 + 空行容忍。
#[test]
fn manifest_empty_and_blank_lines() {
    let tmp = TempDir::new().unwrap();
    let m = Manifest::new_run_in(tmp.path()).unwrap();
    // 空文件
    let (entries, corrupt) = m.read_all();
    assert_eq!(entries.len(), 0);
    assert_eq!(corrupt, 0);

    // 写入空行 + 有效行 + 空行
    let path = m.path().to_path_buf();
    let valid = serde_json::to_string(&make_entry("/a/b1", 50, "safe", "zed", 1000)).unwrap();
    let content = format!("\n{}\n\n", valid);
    fs::write(&path, content).unwrap();

    let (entries, corrupt) = m.read_all();
    assert_eq!(entries.len(), 1);
    assert_eq!(corrupt, 0, "空行不应计为损坏");
}

/// mark_restored / mark_purged:标记后 read_all 对应条目字段更新。
#[test]
fn manifest_mark_restored_and_purged() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "safe", "claude", 1000))
        .unwrap();

    m.mark_restored(Path::new("/a/b1")).unwrap();
    let (entries, _) = m.read_all();
    assert!(entries[0].restored, "b1 应标记为 restored");
    assert!(!entries[0].purged);
    assert!(!entries[1].restored, "b2 不应被标记");

    m.mark_purged(Path::new("/a/b2")).unwrap();
    let (entries, _) = m.read_all();
    assert!(entries[1].purged, "b2 应标记为 purged");
    assert!(!entries[1].restored);
    // b1 的 restored 标记应保留(重写不丢失)
    assert!(entries[0].restored, "b1 的 restored 标记不应丢失");
}

/// mark 未找到路径应返回错误。
#[test]
fn manifest_mark_not_found() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();

    let res = m.mark_restored(Path::new("/nonexistent"));
    assert!(res.is_err(), "标记不存在的条目应返回错误");
}

/// open_in 打开已有 run。
#[test]
fn manifest_open_existing() {
    let tmp = TempDir::new().unwrap();
    let mut m1 = Manifest::new_run_in(tmp.path()).unwrap();
    m1.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    let run_id = m1.run_id().to_string();
    drop(m1);

    let m2 = Manifest::open_in(&run_id, tmp.path()).unwrap();
    let (entries, _) = m2.read_all();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].original, Path::new("/a/b1"));
}

/// open_in 不存在的 run_id 应返回错误。
#[test]
fn manifest_open_nonexistent() {
    let tmp = TempDir::new().unwrap();
    let res = Manifest::open_in("nonexistent-run", tmp.path());
    assert!(res.is_err());
}

/// run_id 唯一性:连续创建两个 run 应得到不同 run_id。
#[test]
fn manifest_run_id_unique() {
    let tmp = TempDir::new().unwrap();
    let m1 = Manifest::new_run_in(tmp.path()).unwrap();
    let m2 = Manifest::new_run_in(tmp.path()).unwrap();
    assert_ne!(m1.run_id(), m2.run_id(), "两个 run 的 run_id 应不同");
}

/// CleanSummary: from_entries 统计正确(按 tier/tool 分组数量 + 大小)。
#[test]
fn clean_summary_from_entries() {
    let entries = vec![
        make_entry("/a/b1", 100, "safe", "claude", 1000),
        make_entry("/a/b2", 200, "safe", "claude", 1000),
        make_entry("/a/b3", 300, "regenerable", "npm", 1000),
    ];
    let s = CleanSummary::from_entries(&entries);
    assert_eq!(s.total_files, 3);
    assert_eq!(s.total_size, 600);
    assert_eq!(s.by_tier.get("safe"), Some(&(2, 300)));
    assert_eq!(s.by_tier.get("regenerable"), Some(&(1, 300)));
    assert_eq!(s.by_tool.get("claude"), Some(&(2, 300)));
    assert_eq!(s.by_tool.get("npm"), Some(&(1, 300)));
    assert_eq!(s.by_tier.get("discovery"), None);
}

/// CleanSummary: 空条目。
#[test]
fn clean_summary_empty() {
    let s = CleanSummary::from_entries(&[]);
    assert_eq!(s.total_files, 0);
    assert_eq!(s.total_size, 0);
    assert!(s.by_tier.is_empty());
    assert!(s.by_tool.is_empty());
}

/// render_table: 生成非空字符串且包含关键信息。
#[test]
fn clean_summary_render_table_nonempty() {
    let entries = vec![
        make_entry("/a/b1", 100, "safe", "claude", 1000),
        make_entry("/a/b2", 200, "regenerable", "npm", 1000),
    ];
    let s = CleanSummary::from_entries(&entries);
    let table = s.render_table();
    assert!(!table.is_empty());
    assert!(table.contains("safe"));
    assert!(table.contains("regenerable"));
    assert!(table.contains("claude"));
    assert!(table.contains("npm"));
    assert!(table.contains("总文件数"));
}

/// to_json: 生成有效 JSON 且字段正确。
#[test]
fn clean_summary_to_json_valid() {
    let entries = vec![
        make_entry("/a/b1", 100, "safe", "claude", 1000),
        make_entry("/a/b2", 200, "regenerable", "npm", 1000),
    ];
    let s = CleanSummary::from_entries(&entries);
    let json = s.to_json().unwrap();
    assert!(!json.is_empty());

    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["total_files"], 2);
    assert_eq!(v["total_size"], 300);
    assert_eq!(v["by_tier"].as_array().unwrap().len(), 2);
    assert_eq!(v["by_tool"].as_array().unwrap().len(), 2);
}

/// R4: should_purge -- 14 天前 -> true。
#[test]
fn should_purge_14_days_old() {
    let entry = make_entry("/a/b1", 100, "safe", "claude", 1000);
    // 14 天 = 14 * 86400 = 1_209_600 秒
    // 恰好 14 天:now = timestamp + 14*86400
    let now = 1000 + 14 * 86_400;
    assert!(should_purge(&entry, 14, now), "恰好 14 天应 purge");
    // 超过 14 天
    let now = 1000 + 15 * 86_400;
    assert!(should_purge(&entry, 14, now), "15 天应 purge");
}

/// R4: should_purge -- 3 天前 -> false。
#[test]
fn should_purge_3_days_old() {
    let entry = make_entry("/a/b1", 100, "safe", "claude", 1000);
    let now = 1000 + 3 * 86_400;
    assert!(!should_purge(&entry, 14, now), "3 天不应 purge");

    // 13 天也不应 purge
    let now = 1000 + 13 * 86_400;
    assert!(!should_purge(&entry, 14, now), "13 天不应 purge");
}

/// R4: should_purge 边界 -- 13 天 23 小时 -> false。
#[test]
fn should_purge_boundary() {
    let entry = make_entry("/a/b1", 100, "safe", "claude", 1000);
    // 14 天 - 1 秒
    let now = 1000 + 14 * 86_400 - 1;
    assert!(!should_purge(&entry, 14, now), "14 天差 1 秒不应 purge");
}

/// HistoryReport: 从 manifest 重建报告。
#[test]
fn history_report_from_manifest() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b3", 300, "regenerable", "npm", 1000))
        .unwrap();

    let report = HistoryReport::from_manifest(&m);
    assert_eq!(report.total_files, 3);
    assert_eq!(report.total_size, 600);
    assert_eq!(report.by_tier.get("safe"), Some(&(2, 300)));
    assert_eq!(report.by_tier.get("regenerable"), Some(&(1, 300)));
    assert_eq!(report.by_rule.get("claude-rule"), Some(&(2, 300)));
    assert_eq!(report.by_rule.get("npm-rule"), Some(&(1, 300)));
    assert_eq!(report.by_tool.get("claude"), Some(&(2, 300)));
    assert_eq!(report.corrupt_lines, 0);
    assert_eq!(report.restored, 0);
    assert_eq!(report.purged, 0);
}

/// HistoryReport: 含 restored/purged 标记。
#[test]
fn history_report_with_marks() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "safe", "claude", 1000))
        .unwrap();
    m.mark_restored(Path::new("/a/b1")).unwrap();
    m.mark_purged(Path::new("/a/b2")).unwrap();

    let report = HistoryReport::from_manifest(&m);
    assert_eq!(report.restored, 1);
    assert_eq!(report.purged, 1);
}

/// HistoryReport: 损坏行计数。
#[test]
fn history_report_corrupt_lines() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    // 写入垃圾行
    let path = m.path().to_path_buf();
    let content = fs::read_to_string(&path).unwrap();
    let new_content = format!("{}{{garbage\n", content);
    fs::write(&path, new_content).unwrap();

    let report = HistoryReport::from_manifest(&m);
    assert_eq!(report.total_files, 1, "只 1 条有效");
    assert_eq!(report.corrupt_lines, 1, "1 行损坏");
}

/// HistoryReport: render_table 非空。
#[test]
fn history_report_render_table() {
    let tmp = TempDir::new().unwrap();
    let mut m = Manifest::new_run_in(tmp.path()).unwrap();
    m.append(&make_entry("/a/b1", 100, "safe", "claude", 1000))
        .unwrap();
    m.append(&make_entry("/a/b2", 200, "regenerable", "npm", 1000))
        .unwrap();

    let report = HistoryReport::from_manifest(&m);
    let table = report.render_table();
    assert!(!table.is_empty());
    assert!(table.contains("claude-rule"));
    assert!(table.contains("safe"));
}
