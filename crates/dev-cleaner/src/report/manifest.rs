//! 从 manifest 重建历史报告(PLAN §5 报告 / §9 `report <run-id>`)。
//!
//! 按 rule_id / tier / tool 分组统计数量 + 大小,
//! 供 `report <run-id>` 子命令重放历史 run。

use std::collections::HashMap;

use crate::core::manifest::{Manifest, ManifestEntry};

/// 历史报告:从 manifest 重建的分组统计。
#[derive(Debug, Clone)]
pub struct HistoryReport {
    pub run_id: String,
    pub total_files: u64,
    pub total_size: u64,
    pub by_rule: HashMap<String, (u64, u64)>,
    pub by_tier: HashMap<String, (u64, u64)>,
    pub by_tool: HashMap<String, (u64, u64)>,
    pub restored: u64,
    pub purged: u64,
    pub corrupt_lines: usize,
}

impl HistoryReport {
    /// 从 manifest 重建(读全部条目 + 损坏行计数)。
    pub fn from_manifest(manifest: &Manifest) -> Self {
        let (entries, corrupt) = manifest.read_all();
        Self::from_entries(&entries, manifest.run_id(), corrupt)
    }

    /// 从条目列表构建(测试 / 复用)。
    pub fn from_entries(entries: &[ManifestEntry], run_id: &str, corrupt_lines: usize) -> Self {
        let mut total_files = 0u64;
        let mut total_size = 0u64;
        let mut by_rule: HashMap<String, (u64, u64)> = HashMap::new();
        let mut by_tier: HashMap<String, (u64, u64)> = HashMap::new();
        let mut by_tool: HashMap<String, (u64, u64)> = HashMap::new();
        let mut restored = 0u64;
        let mut purged = 0u64;

        for e in entries {
            total_files += 1;
            total_size += e.size;
            if e.restored {
                restored += 1;
            }
            if e.purged {
                purged += 1;
            }
            {
                let r = by_rule.entry(e.rule_id.clone()).or_insert((0, 0));
                r.0 += 1;
                r.1 += e.size;
            }
            {
                let t = by_tier.entry(e.tier.clone()).or_insert((0, 0));
                t.0 += 1;
                t.1 += e.size;
            }
            {
                let tool = by_tool.entry(e.tool.clone()).or_insert((0, 0));
                tool.0 += 1;
                tool.1 += e.size;
            }
        }

        Self {
            run_id: run_id.to_string(),
            total_files,
            total_size,
            by_rule,
            by_tier,
            by_tool,
            restored,
            purged,
            corrupt_lines,
        }
    }

    /// 人类可读表格。
    pub fn render_table(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("Run ID: {}\n", self.run_id));
        out.push_str("========================================\n");
        out.push_str(&format!("总文件数 : {}\n", self.total_files));
        out.push_str(&format!(
            "总大小   : {} ({})\n",
            self.total_size,
            format_size(self.total_size)
        ));
        out.push_str(&format!("已 restore: {}\n", self.restored));
        out.push_str(&format!("已 purge  : {}\n", self.purged));
        if self.corrupt_lines > 0 {
            out.push_str(&format!("损坏行    : {} (已跳过)\n", self.corrupt_lines));
        }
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

        out.push_str("按规则:\n");
        out.push_str(&format!("{:<24} {:>8} {:>14}\n", "Rule ID", "数量", "大小"));
        let mut rules: Vec<_> = self.by_rule.iter().collect();
        rules.sort_by(|a, b| a.0.cmp(b.0));
        for (rule, (cnt, sz)) in rules {
            out.push_str(&format!(
                "{:<24} {:>8} {:>14}\n",
                rule,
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
}

/// 渲染历史报告入口(供 CLI `report <run-id>` 调用)。
pub fn render_history_report(manifest: &Manifest) -> HistoryReport {
    HistoryReport::from_manifest(manifest)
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
