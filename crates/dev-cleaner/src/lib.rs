//! dev-cleaner: 安全的磁盘清理工具
//!
//! 清理开发工具(JetBrains / Codex / Claude / OMC / Zed / ccswitch)更新后
//! 遗留的缓存、历史版本、遗留文件。
//!
//! 安全第一(详见 `PLAN.md`):
//! - 6 步纵深路径防御(非 canonicalize 单层)
//! - 移到系统废纸篓(trash crate),由系统提供可逆性
//! - flock 锁文件优先 + 整目录原子 rename(进程安全)
//! - 三层 Tier:Safe(默认)/ Regenerable(opt-in)/ Discovery(只扫描)

pub mod core;
pub mod report;
pub mod rules;
pub mod engine;
pub mod discovery;
pub mod config;
pub mod monitor;
