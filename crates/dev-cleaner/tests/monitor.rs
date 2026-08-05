//! monitor 模块测试。

use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use dev_cleaner::monitor::{check_thresholds, save_trend_to, snapshot, DiskSnapshot};
use rstest::rstest;
use tempfile::NamedTempFile;

fn mk(mount: &str, percent: f32, total: u64) -> DiskSnapshot {
    let used = (total as f64 * percent as f64 / 100.0) as u64;
    DiskSnapshot {
        mount_point: PathBuf::from(mount),
        fs_type: "apfs".to_string(),
        total,
        used,
        available: total - used,
        percent,
    }
}

#[test]
fn snapshot_returns_nonempty_with_sane_fields() {
    let snaps = snapshot();
    assert!(!snaps.is_empty(), "真实环境应至少返回一个挂载点");
    for s in &snaps {
        assert!(s.total > 0, "total 应 > 0: {:?}", s.mount_point);
        assert!(s.percent >= 0.0 && s.percent <= 100.0, "percent 越界: {s:?}");
        assert!(!s.mount_point.as_os_str().is_empty(), "mount_point 不应为空");
        // used 不应超过 total
        assert!(s.used <= s.total, "used > total: {s:?}");
        // available 守恒(允许 used+available 因取整略小于 total)
        assert!(s.used + s.available <= s.total + 1, "守恒失败: {s:?}");
    }
}

#[rstest]
#[case(85.0, 1, vec![("a", 90.0), ("b", 80.0), ("c", 50.0)])]
#[case(50.0, 3, vec![("a", 90.0), ("b", 80.0), ("c", 50.0)])]
#[case(99.0, 0, vec![("a", 90.0), ("b", 80.0), ("c", 50.0)])]
fn check_thresholds_filters(
    #[case] threshold: f32,
    #[case] expected: usize,
    #[case] cases: Vec<(&str, f32)>,
) {
    let snaps: Vec<DiskSnapshot> = cases
        .iter()
        .map(|(m, p)| mk(m, *p, 1_000_000_000))
        .collect();
    let hit = check_thresholds(&snaps, threshold);
    assert_eq!(hit.len(), expected);
    for s in &hit {
        assert!(s.percent >= threshold);
    }
}

#[test]
fn save_trend_to_appends_jsonl_valid() {
    let tmp = NamedTempFile::new().unwrap();
    let path = tmp.path();

    let snaps1 = vec![mk("/", 50.0, 1_000_000)];
    let snaps2 = vec![mk("/System/Volumes/Data", 75.0, 2_000_000)];
    let snaps3: Vec<DiskSnapshot> = vec![];

    save_trend_to(&snaps1, path).unwrap();
    save_trend_to(&snaps2, path).unwrap();
    save_trend_to(&snaps3, path).unwrap();

    let f = std::fs::File::open(path).unwrap();
    let reader = BufReader::new(f);
    let lines: Vec<String> = reader.lines().map(|l| l.unwrap()).collect();
    assert_eq!(lines.len(), 3, "应追加 3 行");

    for (i, line) in lines.iter().enumerate() {
        let v: serde_json::Value = serde_json::from_str(line).expect(&format!("第 {i} 行非有效 JSON"));
        assert!(v.get("timestamp").and_then(|t| t.as_u64()).is_some(), "缺 timestamp");
        assert!(v.get("disks").and_then(|d| d.as_array()).is_some(), "缺 disks 数组");
    }

    // 第三行 disks 为空数组
    let v3: serde_json::Value = serde_json::from_str(&lines[2]).unwrap();
    assert_eq!(v3["disks"].as_array().unwrap().len(), 0);

    // 第一行 disks[0] 字段守恒
    let v1: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    let d0 = &v1["disks"][0];
    assert_eq!(d0["mount_point"].as_str().unwrap(), "/");
    assert_eq!(d0["total"].as_u64().unwrap(), 1_000_000);
    assert_eq!(d0["fs_type"].as_str().unwrap(), "apfs");
}

#[test]
fn disk_snapshot_serde_roundtrip() {
    let s = mk("/", 42.5, 1_000_000);
    let json = serde_json::to_string(&s).unwrap();
    let back: DiskSnapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(s.mount_point, back.mount_point);
    assert_eq!(s.fs_type, back.fs_type);
    assert_eq!(s.total, back.total);
    assert_eq!(s.used, back.used);
    assert_eq!(s.available, back.available);
    assert!((s.percent - back.percent).abs() < f32::EPSILON);
}

#[test]
fn save_trend_to_creates_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join("trends.jsonl");
    // 路径不存在 -> OpenOptions create+append 应创建(父目录需存在)
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    save_trend_to(&[mk("/", 10.0, 100)], &path).unwrap();
    assert!(path.exists());
}
