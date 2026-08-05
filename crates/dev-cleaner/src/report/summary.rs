//! 本次清理摘要:数量 / 大小 / 分类(PLAN §5 报告)。
//!
//! `CleanSummary` 从 `Candidate`(scan 结果)构建,提供人类可读表格 + JSON 报告。

use std::collections::HashMap;

use crate::engine::Candidate;
use thiserror::Error;

/// 摘要序列化错误。
#[derive(Debug, Error)]
pub enum SummaryError {
    #[error("摘要序列化错误: {0}")]
    Serde(#[from] serde_json::Error),
}

/// 本次清理的汇总统计。
#[derive(Debug, Clone)]
pub struct CleanSummary {
    pub total_files: u64,
    pub total_size: u64,
    /// tier -> (count, size)
    pub by_tier: HashMap<String, (u64, u64)>,
    /// tool -> (count, size)
    pub by_tool: HashMap<String, (u64, u64)>,
    /// 跳过数(进程运行中等)。
    pub skipped: u64,
    /// 安全拒绝数。
    pub rejected: u64,
}

impl CleanSummary {
    pub fn new() -> Self {
        Self {
            total_files: 0,
            total_size: 0,
            by_tier: HashMap::new(),
            by_tool: HashMap::new(),
            skipped: 0,
            rejected: 0,
        }
    }

    /// 从候选列表构建摘要(基于 Candidate,不依赖 manifest)。
    pub fn from_candidates(candidates: &[Candidate]) -> Self {
        let mut s = Self::new();
        for c in candidates {
            s.total_files += 1;
            s.total_size += c.size;
            {
                let t = s.by_tier.entry(c.tier.clone()).or_insert((0, 0));
                t.0 += 1;
                t.1 += c.size;
            }
            {
                let tool = s.by_tool.entry(c.tool.clone()).or_insert((0, 0));
                tool.0 += 1;
                tool.1 += c.size;
            }
        }
        s
    }

    /// 人类可读表格(简单对齐,无需 comfy-table)。
    pub fn render_table(&self) -> String {
        let mut out = String::new();
        out.push_str("dev-cleaner 清理摘要\n");
        out.push_str("========================================\n");
        out.push_str(&format!("总文件数 : {}\n", self.total_files));
        out.push_str(&format!(
            "总大小   : {} ({})\n",
            self.total_size,
            format_size(self.total_size)
        ));
        out.push_str(&format!("跳过     : {}\n", self.skipped));
        out.push_str(&format!("安全拒绝 : {}\n", self.rejected));
        out.push('\n');

        out.push_str("按 Tier:\n");
        out.push_str(&format!("{:<14} {:>8} {:>14}\n", "Tier", "数量", "大小"));
        let mut tiers: Vec<_> = self.by_tier.iter().collect();
        tiers.sort_by(|a, b| a.0.cmp(b.0));
        for (tier, (cnt, sz)) in tiers {
            out.push_str(&format!(
                "{:<14} {:>8} {:>14}\n",
                tier,
                cnt,
                format_size(*sz)
            ));
        }
        out.push('\n');

        out.push_str("按工具:\n");
        out.push_str(&format!("{:<14} {:>8} {:>14}\n", "工具", "数量", "大小"));
        let mut tools: Vec<_> = self.by_tool.iter().collect();
        tools.sort_by(|a, b| a.0.cmp(b.0));
        for (tool, (cnt, sz)) in tools {
            out.push_str(&format!(
                "{:<14} {:>8} {:>14}\n",
                tool,
                cnt,
                format_size(*sz)
            ));
        }
        out
    }

    /// JSON 报告。
    pub fn to_json(&self) -> Result<String, SummaryError> {
        let mut by_tier: Vec<serde_json::Value> = Vec::new();
        let mut tiers: Vec<_> = self.by_tier.iter().collect();
        tiers.sort_by(|a, b| a.0.cmp(b.0));
        for (tier, (cnt, sz)) in &tiers {
            by_tier.push(serde_json::json!({
                "tier": tier,
                "count": cnt,
                "size": sz,
            }));
        }

        let mut by_tool: Vec<serde_json::Value> = Vec::new();
        let mut tools: Vec<_> = self.by_tool.iter().collect();
        tools.sort_by(|a, b| a.0.cmp(b.0));
        for (tool, (cnt, sz)) in &tools {
            by_tool.push(serde_json::json!({
                "tool": tool,
                "count": cnt,
                "size": sz,
            }));
        }

        let report = serde_json::json!({
            "total_files": self.total_files,
            "total_size": self.total_size,
            "by_tier": by_tier,
            "by_tool": by_tool,
            "skipped": self.skipped,
            "rejected": self.rejected,
        });
        Ok(serde_json::to_string_pretty(&report)?)
    }
}

impl Default for CleanSummary {
    fn default() -> Self {
        Self::new()
    }
}

fn format_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.2} {}", size, UNITS[unit])
    }
}
