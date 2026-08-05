//! 核心模块:规则引擎、路径安全(PathGuardian 6 步)、Tier 隔离、manifest。
//!
//! 由并行 agent 填充:
//! - `path_guardian`: 6 步纵深路径防御(词法预检 / allowed_roots canonicalize /
//!   walkdir follow_links(false) / 父目录前缀校验 / 设备 ID 跨卷检测 / bundle_id 容器解析)
//! - `rule`: Rule 模型 + 引擎硬约束(post-canonicalize target 须落在 allowed_roots 之下)
//! - `tier`: Safe / Regenerable / Discovery 隔离
//! - `manifest`: JSONL manifest 读写(run-id)

pub mod path_guardian;
pub mod rule;
pub mod tier;
pub mod manifest;
