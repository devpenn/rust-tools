//! 规则模块集成测试:校验 all_rules 返回的规则集合结构正确性。
//!
//! 测试策略:用 `directories::BaseDirs::new()` 获取真实环境路径,
//! 只校验规则结构(id 唯一 / allowed_roots 非空 / tier 约束 / 字段正确性),
//! 不校验路径存在性(允许在无目标工具的 CI 环境运行)。

use dev_cleaner::core::rule::Rule;
use dev_cleaner::core::tier::Tier;
use dev_cleaner::rules::all_rules;
use rstest::{fixture, rstest};

#[fixture]
fn rules() -> Vec<Rule> {
    let dirs = directories::BaseDirs::new().expect("BaseDirs::new 失败");
    all_rules(&dirs)
}

#[rstest]
fn all_rules_nonempty(rules: Vec<Rule>) {
    assert!(rules.len() > 10, "期望 >10 条规则,实际 {}", rules.len());
}

#[rstest]
fn rule_ids_unique(rules: Vec<Rule>) {
    let mut ids: Vec<_> = rules.iter().map(|r| r.id.clone()).collect();
    ids.sort();
    let len_before = ids.len();
    ids.dedup();
    assert_eq!(
        ids.len(),
        len_before,
        "存在重复规则 id: {:?}",
        rules.iter().map(|r| &r.id).collect::<Vec<_>>()
    );
}

#[rstest]
fn all_rules_have_allowed_roots(rules: Vec<Rule>) {
    for r in &rules {
        assert!(
            !r.allowed_roots.is_empty(),
            "规则 {} 的 allowed_roots 为空",
            r.id
        );
    }
}

#[rstest]
fn safe_rules_are_reversible(rules: Vec<Rule>) {
    for r in &rules {
        if r.tier == Tier::Safe {
            assert!(r.reversible, "Safe 层规则 {} 应 reversible=true", r.id);
        }
    }
}

#[rstest]
fn regenerable_rules_have_rebuild_cost(rules: Vec<Rule>) {
    for r in &rules {
        if r.tier == Tier::Regenerable {
            assert!(
                r.rebuild_cost_secs.is_some(),
                "Regenerable 层规则 {} 应声明 rebuild_cost_secs",
                r.id
            );
        }
    }
}

#[rstest]
fn all_rules_validate(rules: Vec<Rule>) {
    for r in &rules {
        r.validate().unwrap_or_else(|e| panic!("规则 {} 校验失败: {}", r.id, e));
    }
}

#[rstest]
fn jetbrains_old_versions_rule(rules: Vec<Rule>) {
    let r = rules
        .iter()
        .find(|r| r.id == "jetbrains_old_versions")
        .expect("应存在 jetbrains_old_versions 规则");
    assert_eq!(r.tool, "jetbrains");
    assert_eq!(r.tier, Tier::Safe);
    assert!(r.reversible);
    assert!(!r.allowed_roots.is_empty());
}

#[rstest]
fn jetbrains_current_cache_is_regenerable(rules: Vec<Rule>) {
    let r = rules
        .iter()
        .find(|r| r.id == "jetbrains_current_cache")
        .expect("应存在 jetbrains_current_cache 规则");
    assert_eq!(r.tier, Tier::Regenerable);
    assert_eq!(r.rebuild_cost_secs, Some(900));
    assert!(r.process_guard.is_some(), "jetbrains_current_cache 应有 process_guard");
}

#[rstest]
fn codex_logs_rule(rules: Vec<Rule>) {
    let r = rules
        .iter()
        .find(|r| r.id == "codex_logs")
        .expect("应存在 codex_logs 规则");
    assert_eq!(r.tool, "codex");
    assert_eq!(r.tier, Tier::Safe);
    assert!(
        r.process_guard.is_some(),
        "codex_logs 应有 process_guard(检测 codex 进程)"
    );
}

#[rstest]
fn history_sessions_not_cleaned(rules: Vec<Rule>) {
    // 历史对话不清(用户需查看历史记录)
    assert!(
        !rules.iter().any(|r| r.id == "claude_old_sessions"),
        "claude projects(历史对话)不应有清理规则"
    );
    assert!(
        !rules.iter().any(|r| r.id == "codex_sessions"),
        "codex sessions(历史对话)不应有清理规则"
    );
}
