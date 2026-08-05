//! Discovery 模块(PLAN §5 Discovery->固化管道)。
//!
//! 扫描大文件/目录,生成候选 Rule 定义,输出候选报告(JSON+table)。
//! 候选经 `config import-discovery` 导入为 draft 规则,`config approve-rule` 激活为 active。
//! draft 规则不参与 clean,只参与 scan;active 才参与 clean。
//!
//! # 安全
//!
//! Discovery 只扫描不删,路径用 `BaseDirs` 解析,不碰系统卷。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::rule::Retention;
use crate::core::tier::Tier;
use crate::engine::compute_size;

// ─────────────────────────── 数据结构 ───────────────────────────

/// 单个候选规则建议(Discovery 扫描产物)。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateRule {
    /// 建议的规则 ID(如 `discovery_jetbrains_datagrip2025.3`)。
    pub suggested_id: String,
    /// 工具名(从路径推断)。
    pub tool: String,
    /// 候选路径。
    pub path: PathBuf,
    /// 字节大小。
    pub size: u64,
    /// 建议的 Tier。
    pub suggested_tier: Tier,
    /// 建议的保留策略。
    pub suggested_retention: Retention,
    /// 建议的重建成本(秒)。Regenerable 层应有此字段。
    pub rebuild_cost_secs: Option<u64>,
}

/// Discovery 报告:候选规则列表。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub candidates: Vec<CandidateRule>,
}

// ─────────────────────────── 扫描 ───────────────────────────

/// 扫描常见 dev 缓存位置,返回超过 `min_size_mb` 的大目录候选。
///
/// 使用 `BaseDirs` 解析路径,不碰系统卷。
pub fn run_discovery(dirs: &directories::BaseDirs, min_size_mb: u64) -> anyhow::Result<DiscoveryReport> {
    let roots = discovery_roots(dirs);
    run_discovery_in(roots, min_size_mb)
}

/// 扫描指定根目录列表(可注入,供测试)。
///
/// 对每个根目录:
/// 1. 遍历其直接子目录,计算大小
/// 2. 子目录大小 >= min_size_mb -> 生成候选
/// 3. 若无大子目录,检查根目录自身
///
/// 按大小降序排序。
pub fn run_discovery_in(roots: Vec<PathBuf>, min_size_mb: u64) -> anyhow::Result<DiscoveryReport> {
    let min_size = min_size_mb.saturating_mul(1024 * 1024);
    let mut candidates = Vec::new();

    for root in &roots {
        if !root.exists() {
            continue;
        }

        // 检查直接子目录
        let mut has_large_child = false;
        if let Ok(rd) = fs::read_dir(root) {
            for entry in rd.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let size = compute_size(&path);
                    if size >= min_size {
                        candidates.push(make_candidate(&path, size));
                        has_large_child = true;
                    }
                }
            }
        }

        // 若无大子目录,检查根目录自身
        if !has_large_child {
            let size = compute_size(root);
            if size >= min_size {
                candidates.push(make_candidate(root, size));
            }
        }
    }

    // 按大小降序排序
    candidates.sort_by(|a, b| b.size.cmp(&a.size));

    Ok(DiscoveryReport { candidates })
}

/// 返回常见 dev 缓存根目录列表(用 `BaseDirs` 解析,跨平台)。
fn discovery_roots(dirs: &directories::BaseDirs) -> Vec<PathBuf> {
    let home = dirs.home_dir().to_path_buf();
    let mut roots = vec![
        home.join(".claude"),
        home.join(".codex"),
        home.join(".npm"),
        home.join(".cargo").join("registry"),
        home.join("go"),
    ];

    // macOS 特定路径
    #[cfg(target_os = "macos")]
    {
        let lib = home.join("Library");
        roots.push(lib.join("Caches").join("JetBrains"));
        roots.push(lib.join("Caches").join("Homebrew"));
        roots.push(lib.join("Caches").join("pip"));
        roots.push(lib.join("Application Support").join("Zed"));
        roots.push(lib.join("Logs").join("JetBrains"));
    }

    // Linux 特定路径
    #[cfg(target_os = "linux")]
    {
        let cache = dirs.cache_dir().map(|c| c.to_path_buf());
        let data = dirs.data_local_dir().map(|d| d.to_path_buf());
        if let Some(c) = &cache {
            roots.push(c.join("JetBrains"));
            roots.push(c.join("Homebrew"));
            roots.push(c.join("pip"));
        }
        if let Some(d) = &data {
            roots.push(d.join("Zed"));
        }
    }

    roots
}

// ─────────────────────────── 候选生成 ───────────────────────────

/// 从路径和大小生成候选规则建议。
fn make_candidate(path: &Path, size: u64) -> CandidateRule {
    let tool = infer_tool(path);
    let suggested_id = make_suggested_id(path, &tool);
    let (suggested_tier, suggested_retention, rebuild_cost_secs) = suggest_rule_props(&tool);

    CandidateRule {
        suggested_id,
        tool,
        path: path.to_path_buf(),
        size,
        suggested_tier,
        suggested_retention,
        rebuild_cost_secs,
    }
}

/// 从路径推断工具名。
fn infer_tool(path: &Path) -> String {
    let s = path.to_string_lossy();
    if s.contains(".claude") {
        "claude"
    } else if s.contains(".codex") {
        "codex"
    } else if s.contains("JetBrains") {
        "jetbrains"
    } else if s.contains("Zed") {
        "zed"
    } else if s.contains(".npm") {
        "npm"
    } else if s.contains(".cargo") {
        "cargo"
    } else if s.contains("Homebrew") {
        "homebrew"
    } else if s.contains("pip") {
        "pip"
    } else if s.ends_with("go") || s.contains("/go/") {
        "go"
    } else {
        "unknown"
    }
    .to_string()
}

/// 生成建议的规则 ID(如 `discovery_jetbrains_datagrip2025.3`)。
fn make_suggested_id(path: &Path, tool: &str) -> String {
    let suffix = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| {
            s.chars()
                .map(|c| if c.is_alphanumeric() || c == '.' { c.to_ascii_lowercase() } else { '_' })
                .collect::<String>()
        })
        .unwrap_or_else(|| "root".to_string());
    format!("discovery_{}_{}", tool, suffix)
}

/// 根据工具名建议 Tier / Retention / rebuild_cost。
fn suggest_rule_props(tool: &str) -> (Tier, Retention, Option<u64>) {
    match tool {
        // 可重生成的缓存:低重建成本
        "npm" | "go" | "cargo" | "homebrew" => {
            (Tier::Regenerable, Retention::All, Some(300))
        }
        // JetBrains 旧版:保留最新 1 个
        "jetbrains" => {
            (Tier::Safe, Retention::KeepLatest { n: 1 }, None)
        }
        // 其他:安全层,清理 14 天前的
        _ => {
            (Tier::Safe, Retention::OlderThan { secs: 14 * 86400 }, None)
        }
    }
}

// ─────────────────────────── 报告渲染 ───────────────────────────

impl DiscoveryReport {
    /// 渲染为人类可读的表格文本。
    pub fn render_table(&self) -> String {
        if self.candidates.is_empty() {
            return "未发现超过阈值的大目录。".to_string();
        }

        let mut out = String::new();
        out.push_str(&format!("Discovery 报告: {} 个候选\n\n", self.candidates.len()));
        out.push_str(&format!(
            "{:<42} {:<10} {:>10} {:<14} {}\n",
            "ID", "Tool", "Size", "Tier", "Path"
        ));
        out.push_str(&"-".repeat(100));
        out.push('\n');

        for c in &self.candidates {
            let size_str = format_size(c.size);
            let tier_str = match c.suggested_tier {
                Tier::Safe => "safe",
                Tier::Regenerable => "regenerable",
                Tier::Discovery => "discovery",
            };
            out.push_str(&format!(
                "{:<42} {:<10} {:>10} {:<14} {}\n",
                c.suggested_id, c.tool, size_str, tier_str, c.path.display()
            ));
        }

        out
    }

    /// 序列化为 JSON 字符串。
    pub fn to_json(&self) -> anyhow::Result<String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| anyhow::anyhow!("JSON 序列化失败: {}", e))
    }
}

/// 格式化字节大小为人类可读字符串。
fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1}G", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1}K", bytes as f64 / 1024.0)
    } else {
        format!("{}B", bytes)
    }
}
