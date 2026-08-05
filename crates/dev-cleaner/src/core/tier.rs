//! Tier 模型:三层安全隔离(Safe / Regenerable / Discovery)。
//!
//! 详见 PLAN.md §5 三层 Tier 模型:
//! - **Safe**(默认):旧版残留、日志、telemetry、过期会话,零重建成本。
//! - **Regenerable**(opt-in):当前版缓存、npm、go-build,有 rebuild_cost。
//! - **Discovery**(只扫描):大文件/目录候选,不删除。
//!
//! Tier 隔离确保 safe 层规则不会误删 regenerable 层内容。

use serde::{Deserialize, Serialize};

/// 清理层级。决定规则默认行为与重建成本预期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// 默认层:旧版残留/日志/telemetry/过期会话,零重建成本。
    Safe,
    /// opt-in 层:当前版缓存/npm/go-build,声明 rebuild_cost。
    Regenerable,
    /// 只扫描层:大文件/目录候选,不删除。
    Discovery,
}

impl Default for Tier {
    /// 默认层级为 Safe(PLAN P1:安全第一,默认回收零成本项)。
    fn default() -> Self {
        Tier::Safe
    }
}

impl Tier {
    /// 该层级是否参与实际删除。
    pub fn deletes(self) -> bool {
        match self {
            Tier::Safe | Tier::Regenerable => true,
            Tier::Discovery => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_default_is_safe() {
        assert_eq!(Tier::default(), Tier::Safe);
    }

    #[test]
    fn tier_serde_roundtrip() {
        for tier in [Tier::Safe, Tier::Regenerable, Tier::Discovery] {
            let json = serde_json::to_string(&tier).unwrap();
            let back: Tier = serde_json::from_str(&json).unwrap();
            assert_eq!(tier, back, "round-trip failed for {:?}", tier);
        }
    }

    #[test]
    fn tier_serde_snake_case() {
        assert_eq!(serde_json::to_string(&Tier::Safe).unwrap(), "\"safe\"");
        assert_eq!(
            serde_json::to_string(&Tier::Regenerable).unwrap(),
            "\"regenerable\""
        );
        assert_eq!(
            serde_json::to_string(&Tier::Discovery).unwrap(),
            "\"discovery\""
        );
    }

    #[test]
    fn discovery_does_not_delete() {
        assert!(Tier::Safe.deletes());
        assert!(Tier::Regenerable.deletes());
        assert!(!Tier::Discovery.deletes());
    }
}
