//! 磁盘监控模块(PLAN §11):定期采样磁盘使用、阈值告警、历史趋势。
//!
//! 实现要点:
//! - `snapshot()` 用 `sysinfo::Disks::new_with_refreshed_list()` 采样所有挂载点。
//! - `run_monitor()` 守护态循环:采样 -> 阈值检查(`tracing::warn!`) -> 追加趋势 -> sleep。
//! - `save_trend()` 追加 JSONL 到 `data_local_dir/dev-cleaner/trends.jsonl`,
//!   每行 `{"timestamp": <unix_secs>, "disks": [...]}`。`save_trend_to()` 供测试。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 单个磁盘/挂载点的使用快照。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskSnapshot {
    /// 挂载点(如 `/`、`/System/Volumes/Data`)。
    pub mount_point: PathBuf,
    /// 文件系统类型(如 `apfs`、`hfs`)。
    pub fs_type: String,
    /// 总容量(字节)。
    pub total: u64,
    /// 已用(字节)。
    pub used: u64,
    /// 可用(字节)。
    pub available: u64,
    /// 使用率(0.0-100.0)。
    pub percent: f32,
}

/// 采样当前所有磁盘使用情况(用 `sysinfo::Disks`)。
///
/// 对每个磁盘映射:mount_point / fs_type / total / available / used=total-available /
/// percent=used/total*100(total>0 时否则 0.0)。
pub fn snapshot() -> Vec<DiskSnapshot> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .list()
        .iter()
        .map(|d| {
            let total = d.total_space();
            let available = d.available_space();
            // used 不超过 total(防御性:某些虚拟文件系统可能 available > total)。
            let used = total.saturating_sub(available);
            let percent = if total > 0 {
                ((used as f64 / total as f64) * 100.0) as f32
            } else {
                0.0
            };
            DiskSnapshot {
                mount_point: d.mount_point().to_path_buf(),
                fs_type: format!("{:?}", d.file_system()),
                total,
                used,
                available,
                percent,
            }
        })
        .collect()
}

/// 返回使用率 >= `threshold` 的快照引用(纯函数,便于测试)。
pub fn check_thresholds<'a>(
    snapshots: &'a [DiskSnapshot],
    threshold: f32,
) -> Vec<&'a DiskSnapshot> {
    snapshots
        .iter()
        .filter(|s| s.percent >= threshold)
        .collect()
}

/// 守护态:循环采样,超 `threshold_pct` 告警,存趋势。
///
/// 无限循环,直到 Ctrl+C。每轮:
/// 1. `snapshot()`
/// 2. 对每个超阈值的 disk `tracing::warn!`
/// 3. `save_trend(&snaps)`(忽略错误,`tracing::warn!`)
/// 4. `sleep(interval_secs)`
pub fn run_monitor(interval_secs: u64, threshold_pct: f32) {
    loop {
        let snaps = snapshot();
        for s in check_thresholds(&snaps, threshold_pct) {
            tracing::warn!(
                mount_point = %s.mount_point.display(),
                percent = %s.percent,
                used = %s.used,
                "磁盘使用超阈值"
            );
        }
        if let Err(e) = save_trend(&snaps) {
            tracing::warn!(error = %e, "保存趋势失败");
        }
        std::thread::sleep(std::time::Duration::from_secs(interval_secs));
    }
}

/// 趋势记录(一行 JSONL)。仅 Serialize(写盘);读回校验在测试中用 `serde_json::Value`。
#[derive(Debug, Clone, Serialize)]
struct TrendRecord<'a> {
    timestamp: u64,
    disks: &'a [DiskSnapshot],
}

/// 保存趋势到 JSONL(`data_local_dir/dev-cleaner/trends.jsonl`)。
///
/// 解析 `data_local_dir`,创建 `dev-cleaner` 子目录,委托 `save_trend_to`。
pub fn save_trend(snapshots: &[DiskSnapshot]) -> std::io::Result<()> {
    let base = directories::BaseDirs::new()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "无法解析用户目录"))?;
    let dir = base.data_local_dir().join("dev-cleaner");
    std::fs::create_dir_all(&dir)?;
    save_trend_to(snapshots, &dir.join("trends.jsonl"))
}

/// 追加一条趋势记录到指定 `path`(JSONL)。
///
/// 每行:`{"timestamp": <unix_secs>, "disks": [...]}`。文件不存在则创建。
pub fn save_trend_to(snapshots: &[DiskSnapshot], path: &Path) -> std::io::Result<()> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let record = TrendRecord {
        timestamp,
        disks: snapshots,
    };
    let line = serde_json::to_string(&record).map_err(|e| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e)
    })?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    file.write_all(line.as_bytes())?;
    file.write_all(b"\n")?;
    Ok(())
}
