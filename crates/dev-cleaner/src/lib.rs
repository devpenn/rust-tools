//! dev-cleaner: 安全的磁盘清理工具
//!
//! 清理开发工具(JetBrains / Codex / Claude / OMC / Zed / ccswitch)更新后
//! 遗留的缓存、历史版本、遗留文件。
//!
//! 安全第一(详见 `PLAN.md`):
//! - 6 步纵深路径防御(非 canonicalize 单层)
//! - trash-only 可逆默认(不可关闭),manifest + restore / purge
//! - flock 锁文件优先 + 整目录原子 rename(进程安全)
//! - 三层 Tier:Safe(默认)/ Regenerable(opt-in)/ Discovery(只扫描)
//!
//! 共识规划:Planner -> Architect -> Critic 两轮,APPROVE(deliberate 模式)。

pub mod core;
pub mod report;
pub mod rules;
pub mod engine;
pub mod discovery;
pub mod config;
pub mod monitor;
