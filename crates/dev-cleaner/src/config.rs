//! Config 模块:config.toml 读写 + 规则状态管理(draft/active)。
//!
//! - `config init`:生成默认 config.toml 模板
//! - `config show`:显示当前规则概要
//! - `config import-discovery <report.json>`:导入候选为 draft 规则
//! - `config approve-rule <id>`:激活 draft 为 active
//!
//! draft 规则不参与 clean(只参与 scan 报告);active 规则参与 clean。
//!
//! config 路径:`data_local_dir/dev-cleaner/config.toml`。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::rule::{Rule, TargetSpec};
use crate::discovery::{CandidateRule, DiscoveryReport};

// ─────────────────────────── 数据结构 ───────────────────────────

/// 规则状态:draft(草稿,不参与 clean)或 active(活跃,参与 clean)。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RuleStatus {
    Draft,
    Active,
}

/// config.toml 中的自定义规则条目:规则定义 + 状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigRule {
    pub rule: Rule,
    pub status: RuleStatus,
}

/// config.toml 顶层结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 用户白名单(显式保留的版本,如 `["2025.3"]`)。
    pub keep_versions: Vec<String>,
    /// 隔离区保留天数(purge 阈值),默认 14。
    #[serde(default = "default_retention_days")]
    pub retention_days: u64,
    /// 自定义规则(draft + active)。
    pub custom_rules: Vec<ConfigRule>,
}

fn default_retention_days() -> u64 {
    14
}

impl Default for Config {
    fn default() -> Self {
        Config {
            keep_versions: Vec::new(),
            retention_days: 14,
            custom_rules: Vec::new(),
        }
    }
}

// ─────────────────────────── 路径 ───────────────────────────

/// 返回 config.toml 的默认路径:`data_local_dir/dev-cleaner/config.toml`。
fn config_path() -> anyhow::Result<PathBuf> {
    let dirs = directories::BaseDirs::new()
        .ok_or_else(|| anyhow::anyhow!("无法定位用户目录"))?;
    Ok(dirs.data_local_dir().join("dev-cleaner").join("config.toml"))
}

// ─────────────────────────── Config impl ───────────────────────────

impl Config {
    /// 从默认路径加载 config。文件不存在则返回 Default。
    pub fn load() -> anyhow::Result<Self> {
        let path = config_path()?;
        Self::load_from(&path)
    }

    /// 从指定路径加载 config(供测试注入)。
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("读取 config 失败: {}", e))?;
        if content.trim().is_empty() {
            return Ok(Self::default());
        }
        toml::from_str(&content).map_err(|e| anyhow::anyhow!("解析 config 失败: {}", e))
    }

    /// 保存到默认路径。
    pub fn save(&self) -> anyhow::Result<()> {
        let path = config_path()?;
        self.save_to(&path)
    }

    /// 保存到指定路径(供测试注入)。
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow::anyhow!("创建 config 目录失败: {}", e))?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| anyhow::anyhow!("序列化 config 失败: {}", e))?;
        std::fs::write(path, content)
            .map_err(|e| anyhow::anyhow!("写入 config 失败: {}", e))?;
        Ok(())
    }

    /// 生成默认配置模板并保存到默认路径。
    pub fn init() -> anyhow::Result<()> {
        let config = Self::default();
        config.save()
    }

    /// 导入 Discovery 候选为 draft 规则,保存到默认路径。返回导入数量。
    pub fn import_discovery(report: &DiscoveryReport) -> anyhow::Result<usize> {
        let path = config_path()?;
        Self::import_discovery_to(report, &path)
    }

    /// 导入 Discovery 候选为 draft 规则,保存到指定路径(供测试注入)。
    pub fn import_discovery_to(report: &DiscoveryReport, path: &Path) -> anyhow::Result<usize> {
        let mut config = Self::load_from(path).unwrap_or_default();
        for c in &report.candidates {
            let rule = candidate_to_rule(c);
            // 避免重复导入同 id 的规则
            if !config.custom_rules.iter().any(|cr| cr.rule.id == rule.id) {
                config.custom_rules.push(ConfigRule {
                    rule,
                    status: RuleStatus::Draft,
                });
            }
        }
        let count = report.candidates.len();
        config.save_to(path)?;
        Ok(count)
    }

    /// 将 draft 规则激活为 active,保存到默认路径。
    pub fn approve_rule(id: &str) -> anyhow::Result<()> {
        let path = config_path()?;
        Self::approve_rule_at(id, &path)
    }

    /// 将 draft 规则激活为 active,保存到指定路径(供测试注入)。
    pub fn approve_rule_at(id: &str, path: &Path) -> anyhow::Result<()> {
        let mut config = Self::load_from(path)?;
        let found = config.custom_rules.iter_mut().find(|cr| cr.rule.id == id);
        match found {
            Some(cr) => {
                cr.status = RuleStatus::Active;
                config.save_to(path)?;
                Ok(())
            }
            None => Err(anyhow::anyhow!("未找到规则: {}", id)),
        }
    }

    /// 返回 status=Active 的规则列表。
    pub fn active_rules(&self) -> Vec<Rule> {
        self.custom_rules
            .iter()
            .filter(|cr| cr.status == RuleStatus::Active)
            .map(|cr| cr.rule.clone())
            .collect()
    }

    /// 返回 status=Draft 的规则列表。
    pub fn draft_rules(&self) -> Vec<Rule> {
        self.custom_rules
            .iter()
            .filter(|cr| cr.status == RuleStatus::Draft)
            .map(|cr| cr.rule.clone())
            .collect()
    }
}

// ─────────────────────────── 候选 -> Rule 转换 ───────────────────────────

/// 将 CandidateRule 转为 Rule(用于 import_discovery)。
///
/// - allowed_roots = 候选路径本身(安全:不过度授权父目录)
/// - target = Path(精确匹配该路径)
fn candidate_to_rule(c: &CandidateRule) -> Rule {
    Rule {
        id: c.suggested_id.clone(),
        tool: c.tool.clone(),
        tier: c.suggested_tier,
        allowed_roots: vec![c.path.clone()],
        target: TargetSpec::Path { path: c.path.clone() },
        retention: c.suggested_retention.clone(),
        process_guard: None,
        reversible: true,
        rebuild_cost_secs: c.rebuild_cost_secs,
    }
}
