//! JSONL manifest 读写:可逆性的承重模块(PLAN §5 可逆性)。
//!
//! 每 run 一个 `<run-id>.jsonl` 文件,每行一条 `ManifestEntry`。
//! `read_all` 容忍损坏行(R6):逐行解析,损坏行跳过并计数,
//! 不因一行损坏丢弃全部。
//!
//! run-id = `<nanos-hex>-<pid>-<counter>`,纯系统时间 + 进程 ID +
//! 进程内原子计数,不依赖外部随机源。

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::warn;

/// manifest 读写错误。
#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("manifest I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("manifest 序列化错误: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("manifest 条目未找到: {0}")]
    NotFound(String),
    #[error("无法定位 data 目录")]
    NoDataDir,
}

/// 一条 manifest 记录:对应一次"移动到隔离区"操作。
///
/// `tier` 用 `String` 避免跨模块依赖(若 agent-rule 的 Tier 可用可 use,
/// 但为解耦用 String 更稳,同 PLAN 注释)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// 原始路径(移动前)。
    pub original: PathBuf,
    /// canonicalize 后的路径。
    pub canonical: PathBuf,
    /// 字节大小。
    pub size: u64,
    /// SHA-256(小文件全算,大文件可采样;可为 None)。
    pub sha256: Option<String>,
    /// 隔离区路径。
    pub trash_path: PathBuf,
    /// 规则 ID。
    pub rule_id: String,
    /// 工具名(by_tool 统计用;与 rule_id 独立,对应 Rule.tool)。
    pub tool: String,
    /// Tier:"safe" / "regenerable" / "discovery"(String 避免跨模块依赖)。
    pub tier: String,
    /// Unix 秒。
    pub timestamp: u64,
    /// 是否已 restore。
    pub restored: bool,
    /// 是否已 purge。
    pub purged: bool,
}

/// 一个 run 的 manifest 文件(JSONL)。
///
/// 不持有 File 句柄:每次 `append` 以 append 模式打开,
/// `mark_*` 读取全部后重写。调用方应在 flock 下操作以保证一致性。
#[derive(Debug, Clone)]
pub struct Manifest {
    run_id: String,
    path: PathBuf,
}

impl Manifest {
    /// 创建新 run:生成 run-id,在默认 data 目录下创建 `<run-id>.jsonl`。
    pub fn new_run() -> Result<Self, ManifestError> {
        let dir = default_runs_dir()?;
        Self::new_run_in(&dir)
    }

    /// 在指定目录下创建新 run(测试 / 自定义路径用)。
    pub fn new_run_in(dir: &Path) -> Result<Self, ManifestError> {
        let run_id = generate_run_id();
        let path = dir.join(format!("{}.jsonl", run_id));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // 创建空文件(若已存在则截断——run-id 唯一,不会冲突)
        File::create(&path)?;
        Ok(Self { run_id, path })
    }

    /// 打开历史 run(默认 data 目录)。
    pub fn open(run_id: &str) -> Result<Self, ManifestError> {
        let dir = default_runs_dir()?;
        Self::open_in(run_id, &dir)
    }

    /// 在指定目录下打开历史 run(测试用)。
    pub fn open_in(run_id: &str, dir: &Path) -> Result<Self, ManifestError> {
        let path = dir.join(format!("{}.jsonl", run_id));
        if !path.exists() {
            return Err(ManifestError::NotFound(run_id.to_string()));
        }
        Ok(Self {
            run_id: run_id.to_string(),
            path,
        })
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 追加一条记录(一行 JSON)。
    pub fn append(&mut self, entry: &ManifestEntry) -> Result<(), ManifestError> {
        let mut file = OpenOptions::new().append(true).open(&self.path)?;
        let line = serde_json::to_string(entry)?;
        writeln!(file, "{}", line)?;
        Ok(())
    }

    /// 读取全部条目,容忍损坏行(R6)。
    ///
    /// 返回 `(成功解析的条目, 损坏行数)`。
    /// 损坏行(解析失败的 JSON 行)被跳过并计数,
    /// 不因一行损坏丢弃整个 manifest。
    pub fn read_all(&self) -> (Vec<ManifestEntry>, usize) {
        read_all_from(&self.path)
    }

    /// 标记某条目为已 restore(按 `original` 路径匹配)。
    pub fn mark_restored(&mut self, original: &Path) -> Result<(), ManifestError> {
        self.mark_field(original, |e| e.restored = true)
    }

    /// 标记某条目为已 purge(按 `original` 路径匹配)。
    pub fn mark_purged(&mut self, original: &Path) -> Result<(), ManifestError> {
        self.mark_field(original, |e| e.purged = true)
    }

    /// 内部:读取全部 -> 修改匹配条目 -> 重写整个文件。
    fn mark_field<F>(&mut self, original: &Path, f: F) -> Result<(), ManifestError>
    where
        F: FnOnce(&mut ManifestEntry),
    {
        let (mut entries, _corrupt) = self.read_all();
        let mut found = false;
        for e in &mut entries {
            if e.original == original {
                f(e);
                found = true;
                break;
            }
        }
        if !found {
            return Err(ManifestError::NotFound(original.display().to_string()));
        }
        rewrite_all(&self.path, &entries)?;
        Ok(())
    }
}

/// purge 生命周期判定(R4):条目 `timestamp` 是否超过 `retention_days`。
///
/// `now` 为当前 Unix 秒。返回 `true` 表示该条目可被 purge。
pub fn should_purge(entry: &ManifestEntry, retention_days: u64, now: u64) -> bool {
    let retention_secs = retention_days
        .checked_mul(24 * 60 * 60)
        .unwrap_or(u64::MAX);
    now.saturating_sub(entry.timestamp) >= retention_secs
}

// ---- 内部辅助 ----

/// 从 JSONL 文件逐行解析,返回 (成功条目, 损坏行数)。
fn read_all_from(path: &Path) -> (Vec<ManifestEntry>, usize) {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            warn!(error = %e, path = %path.display(), "manifest 文件无法打开,返回空");
            return (Vec::new(), 0);
        }
    };
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    let mut corrupt = 0usize;
    for (lineno, line) in reader.lines().enumerate() {
        let line = match line {
            Ok(l) => l,
            Err(_) => {
                corrupt += 1;
                warn!(line = lineno + 1, "manifest 读取行错误,跳过");
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<ManifestEntry>(trimmed) {
            Ok(e) => entries.push(e),
            Err(_) => {
                corrupt += 1;
                warn!(line = lineno + 1, "manifest 损坏行,跳过");
            }
        }
    }
    (entries, corrupt)
}

/// 重写整个 JSONL 文件(用于 mark_* 操作)。
fn rewrite_all(path: &Path, entries: &[ManifestEntry]) -> Result<(), ManifestError> {
    let mut file = File::create(path)?;
    for e in entries {
        let line = serde_json::to_string(e)?;
        writeln!(file, "{}", line)?;
    }
    Ok(())
}

fn default_runs_dir() -> Result<PathBuf, ManifestError> {
    let base = directories::BaseDirs::new()
        .ok_or(ManifestError::NoDataDir)?
        .data_local_dir()
        .to_path_buf();
    Ok(base.join("dev-cleaner").join("runs"))
}

/// 生成 run-id:`<nanos-hex>-<pid>-<counter>`。
///
/// 纯系统时间 + 进程 ID + 进程内原子计数,不依赖外部随机源或 uuid crate。
fn generate_run_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    let ctr = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{}-{}", now_nanos, pid, ctr)
}
