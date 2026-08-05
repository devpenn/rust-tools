//! 执行引擎:扫描 / 清理 / 还原 / purge(PLAN §5 架构、§4 场景2 进程安全)。
//!
//! 引擎是集成层,调用 path_guardian / rule / manifest / report / rules 模块,
//! 不重定义它们的类型。设计为可注入规则(便于测试,PLAN §10 e2e)。
//!
//! # 安全约束
//!
//! - **trash-only**:唯一删除原语 = `std::fs::rename` 到隔离区(同卷原子)。
//!   无 `rm` / `remove_dir_all` 路径(purge 例外,见 `run_purge`)。
//! - **6 步路径校验**:每个候选调 `PathGuardian::validate_target`。
//! - **进程安全**:`LockFile` 用 `fs2::try_lock_exclusive`(非阻塞);
//!   `ProcessName` 用 `sysinfo` 遍历进程名。运行中 -> 跳过。
//! - **Discovery tier 不删**:`Tier::deletes() == false`。
//! - **jetbrains_old_versions 特殊**:retention=All + Glob `*`,引擎对每个
//!   匹配目录调 `is_current_version`,跳过当前版,只删旧版。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::manifest::{Manifest, ManifestEntry};
use crate::core::path_guardian::{GuardError, PathGuardian};
use crate::core::rule::{
    is_current_version, ProcessGuard, Retention, Rule, RuleId, TargetSpec,
};
use crate::core::tier::Tier;
use crate::report::summary::CleanSummary;
use crate::rules::all_rules;

use thiserror::Error;
use tracing::{info, warn};

// ─────────────────────────── 错误 ───────────────────────────

/// 引擎错误。
#[derive(Debug, Error)]
pub enum EngineError {
    #[error("I/O 错误: {0}")]
    Io(#[from] io::Error),
    #[error("manifest 错误: {0}")]
    Manifest(#[from] crate::core::manifest::ManifestError),
    #[error("路径安全错误: {0}")]
    Guard(#[from] GuardError),
    #[error("无法定位 data 目录用于隔离区")]
    NoDataDir,
    #[error("隔离区创建失败: {0}")]
    QuarantineSetup(String),
    #[error("manifest 未找到 run_id: {0}")]
    RunNotFound(String),
    #[error("用户取消操作")]
    Cancelled,
}

// ─────────────────────────── 数据结构 ───────────────────────────

/// 单个清理候选(scan 结果条目)。
#[derive(Debug, Clone)]
pub struct Candidate {
    /// 候选路径(canonicalize 前,用于后续 validate + rename)。
    pub path: PathBuf,
    /// 字节大小(文件 = len,目录 = 递归求和)。
    pub size: u64,
    /// 来源规则 ID。
    pub rule_id: RuleId,
    /// 来源 tier(字符串形式,便于报告)。
    pub tier: String,
}

/// 扫描结果:摘要 + 候选列表。
#[derive(Debug, Clone)]
pub struct ScanResult {
    pub summary: CleanSummary,
    pub candidates: Vec<Candidate>,
}

/// 执行统计(用于退出码判定)。
#[derive(Debug, Clone, Default)]
pub struct ExecStats {
    /// 成功 trash 到隔离区的数量。
    pub cleaned: u64,
    /// 成功 trash 的字节数。
    pub cleaned_size: u64,
    /// 因进程运行中跳过的数量。
    pub skipped: u64,
    /// 因路径安全校验拒绝的数量。
    pub rejected: u64,
}

impl ExecStats {
    pub fn exit_code(&self) -> i32 {
        if self.cleaned > 0 {
            0
        } else if self.rejected > 0 {
            3
        } else if self.skipped > 0 {
            2
        } else {
            0
        }
    }
}

// ─────────────────────────── tier 字符串映射 ───────────────────────────

/// Tier -> 字符串(ManifestEntry.tier 用 String,不改 tier.rs)。
pub fn tier_str(t: Tier) -> &'static str {
    match t {
        Tier::Safe => "safe",
        Tier::Regenerable => "regenerable",
        Tier::Discovery => "discovery",
    }
}

/// 字符串 -> Tier(CLI `--tier` 参数解析)。
pub fn parse_tier(s: &str) -> Result<Tier, String> {
    match s.to_ascii_lowercase().as_str() {
        "safe" => Ok(Tier::Safe),
        "regenerable" => Ok(Tier::Regenerable),
        "discovery" => Ok(Tier::Discovery),
        "all" => Err("--tier all 已废弃:不传 --tier 即扫描所有 tier".into()),
        other => Err(format!("未知 tier: {} (safe|regenerable|discovery)", other)),
    }
}

/// 判定 rule 是否被 tier_filter 选中。
/// `None` = 所有 tier;`Some(t)` = 仅该 tier。
fn tier_matches(rule_tier: Tier, filter: Option<Tier>) -> bool {
    match filter {
        None => true,
        Some(t) => rule_tier == t,
    }
}

// ─────────────────────────── 时间辅助 ───────────────────────────

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ─────────────────────────── 大小计算 ───────────────────────────

/// 计算路径大小:文件用 metadata.len;目录用 walkdir 递归求和。
/// 不跟随符号链接(步 3)。
pub fn compute_size(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => meta.len(),
        Ok(meta) if meta.file_type().is_dir() => {
            let mut total = 0u64;
            for entry in walkdir::WalkDir::new(path).follow_links(false) {
                match entry {
                    Ok(e) => {
                        if e.file_type().is_file() {
                            if let Ok(m) = e.metadata() {
                                total += m.len();
                            }
                        }
                    }
                    Err(_) => continue,
                }
            }
            total
        }
        _ => 0,
    }
}

// ─────────────────────────── 进程安全 ───────────────────────────

/// 检测进程是否运行中。
///
/// `LockFile`:`fs2::try_lock_exclusive`(非阻塞),失败 = 运行中。
/// `ProcessName`:`sysinfo` 遍历进程名匹配。
///
/// 返回 `true` = 运行中(应跳过);`false` = 未运行(可清理)。
pub fn is_process_running(guard: &ProcessGuard) -> bool {
    match guard {
        ProcessGuard::LockFile { path } => {
            // 确保父目录存在
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            match fs::OpenOptions::new().create(true).read(true).write(true).open(path) {
                Ok(file) => {
                    use fs2::FileExt;
                    match file.try_lock_exclusive() {
                        Ok(()) => {
                            // 锁成功:进程未运行。释放锁供后续 rename 使用。
                            // 注意:释放后至 rename 仍有 TOCTOU 窗口(PLAN §4 场景2 残余声明)。
                            let _ = file.unlock();
                            false
                        }
                        Err(_) => {
                            // EWOULDBLOCK:进程持锁,运行中
                            info!(lock = %path.display(), "进程运行中(锁文件占用),跳过");
                            true
                        }
                    }
                }
                Err(e) => {
                    warn!(error = %e, lock = %path.display(), "锁文件打开失败,保守跳过");
                    true
                }
            }
        }
        ProcessGuard::ProcessName { name } => {
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
            let mut sys = sysinfo::System::new();
            sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::new().with_exe(UpdateKind::Always),
            );
            let running = sys
                .processes()
                .values()
                .any(|p| p.name().to_string_lossy().contains(name.as_str()));
            if running {
                info!(process = %name, "进程运行中,跳过");
            }
            running
        }
    }
}

// ─────────────────────────── glob 匹配 ───────────────────────────

/// 简化 glob 匹配(无 glob crate 依赖)。
///
/// 支持:
/// - `*`:匹配单层(根下所有直接子条目)
/// - `prefix/*`:匹配根下 `prefix/` 的直接子条目
/// - `literal`:精确匹配
///
/// 对 `*` 返回 root 下所有直接子条目(非递归);
/// 对 `sessions/*` 返回 root/sessions/ 下所有直接子条目。
fn glob_candidates(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();

    if pattern == "*" {
        // 根下所有直接子条目
        if let Ok(rd) = fs::read_dir(root) {
            for entry in rd.flatten() {
                out.push(entry.path());
            }
        }
        return out;
    }

    if let Some(prefix) = pattern.strip_suffix("/*") {
        // prefix/* : root/prefix/ 下所有直接子条目
        let dir = root.join(prefix);
        if let Ok(rd) = fs::read_dir(&dir) {
            for entry in rd.flatten() {
                out.push(entry.path());
            }
        }
        return out;
    }

    // 字面量:root/pattern
    let p = root.join(pattern);
    if p.exists() {
        out.push(p);
    }
    out
}

// ─────────────────────────── 候选解析 ───────────────────────────

/// 解析 rule 的 target 为候选路径列表(未经 PathGuardian 校验)。
///
/// 返回 `(候选路径, 该 rule 的 allowed_roots 副本)`。
/// 对 BundleId:解析容器路径后遍历 Caches 子目录。
fn resolve_targets(rule: &Rule) -> Vec<PathBuf> {
    match &rule.target {
        TargetSpec::Path { path } => {
            if path.exists() {
                vec![path.clone()]
            } else {
                Vec::new()
            }
        }
        TargetSpec::Glob { pattern } => {
            let mut out = Vec::new();
            for root in &rule.allowed_roots {
                for p in glob_candidates(root, pattern) {
                    // 过滤符号链接:PathGuardian 会拒绝符号链接(步3 不跟随),
                    // 且避免 KeepLatest 在 validate 前误保留符号链接、清真实目录
                    // (如 omc 用符号链接做版本别名 4.15.1->4.15.6,应保留真实目录 4.15.6)
                    let is_symlink = fs::symlink_metadata(&p)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    if !is_symlink {
                        out.push(p);
                    }
                }
            }
            out
        }
        TargetSpec::BundleId { id } => {
            // 简化:解析容器 Caches + WebKit 子目录内容
            let mut out = Vec::new();
            if let Ok(caches) =
                PathGuardian::resolve_container_path(id, Path::new("Library/Caches"))
            {
                if caches.exists() {
                    if let Ok(rd) = fs::read_dir(&caches) {
                        for entry in rd.flatten() {
                            out.push(entry.path());
                        }
                    }
                }
            }
            if let Ok(webkit) =
                PathGuardian::resolve_container_path(id, Path::new("Library/WebKit"))
            {
                if webkit.exists() {
                    if let Ok(rd) = fs::read_dir(&webkit) {
                        for entry in rd.flatten() {
                            out.push(entry.path());
                        }
                    }
                }
            }
            out
        }
    }
}

// ─────────────────────────── retention 应用 ───────────────────────────

/// 对候选列表应用 retention,返回待删列表(可注入 app_dirs)。
///
/// - `KeepLatest{n}`:按版本号(自然排序)或 mtime 降序排,保留前 n,其余待删。
/// - `OlderThan{secs}`:mtime < now - secs 的待删。
/// - `All`:全部待删。
///
/// **jetbrains_old_versions 特殊**:retention=All + Glob `*`,对每个匹配目录
/// 调 `is_current_version`,跳过当前版,只删旧版。
fn apply_retention_with(candidates: &[PathBuf], rule: &Rule, app_dirs: &[PathBuf]) -> Vec<PathBuf> {
    if candidates.is_empty() {
        return Vec::new();
    }

    // jetbrains_old_versions 特殊处理
    if rule.id == "jetbrains_old_versions" {
        return apply_jetbrains_old_versions(candidates, app_dirs);
    }

    // jetbrains_current_cache 特殊处理:只保留当前版(旧版由 old_versions 清)
    if rule.id == "jetbrains_current_cache" {
        return apply_jetbrains_current_cache(candidates, app_dirs);
    }

    match rule.retention {
        Retention::All => candidates.to_vec(),
        Retention::OlderThan { secs } => {
            let now = now_secs();
            let threshold = now.saturating_sub(secs);
            candidates
                .iter()
                .filter(|p| {
                    if let Ok(meta) = fs::symlink_metadata(p) {
                        if let Ok(mtime) = meta.modified() {
                            if let Ok(elapsed) = mtime.duration_since(UNIX_EPOCH) {
                                return elapsed.as_secs() < threshold;
                            }
                        }
                    }
                    false
                })
                .cloned()
                .collect()
        }
        Retention::KeepLatest { n } => {
            // 按 mtime 降序排,保留前 n
            let mut sorted: Vec<(PathBuf, u64)> = candidates
                .iter()
                .filter_map(|p| {
                    fs::symlink_metadata(p)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| (p.clone(), d.as_secs()))
                })
                .collect();
            sorted.sort_by(|a, b| b.1.cmp(&a.1)); // 降序
            sorted
                .into_iter()
                .skip(n)
                .map(|(p, _)| p)
                .collect()
        }
    }
}

/// jetbrains_old_versions:解析 product+version,调 is_current_version 跳过当前版。
///
/// 目录名格式:`<Product><Version>`(如 `DataGrip2025.3`、`IntelliJIdea2026.1`)。
/// 用正则不可用(无 regex crate),手动解析:从尾部找首个数字作为版本起点。
fn apply_jetbrains_old_versions(candidates: &[PathBuf], app_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut to_delete = Vec::new();

    for cand in candidates {
        let name = match cand.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };

        // 解析 product + version:从左找首个数字(版本号起点)
        // 版本号格式 <YYYY>.<R>(如 2025.3),含 ".";product 名不含数字
        let split_pos = name
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|(i, _)| i)
            .unwrap_or(0);

        if split_pos == 0 || split_pos >= name.len() {
            // 无版本号,跳过(保守)
            warn!(dir = %name, "jetbrains 目录无版本号,跳过");
            continue;
        }

        let product = &name[..split_pos];
        let version = &name[split_pos..];

        if is_current_version(product, version, app_dirs, &[]) {
            info!(product = %product, version = %version, "当前版本,保留");
            continue;
        }

        to_delete.push(cand.clone());
    }

    to_delete
}

/// jetbrains_current_cache:只保留当前版目录(旧版由 jetbrains_old_versions 清理)。
///
/// 避免旧版同时被 Safe(old_versions)和 Regenerable(current_cache)重复扫,
/// 职责清晰:旧版=零成本清,当前版=opt-in 重建索引(~15min)。
fn apply_jetbrains_current_cache(candidates: &[PathBuf], app_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut to_delete = Vec::new();
    for cand in candidates {
        let name = match cand.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        // 解析 product + version:从左找首个数字(与 apply_jetbrains_old_versions 同逻辑)
        let split_pos = name
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit())
            .map(|(i, _)| i)
            .unwrap_or(0);
        if split_pos == 0 || split_pos >= name.len() {
            continue;
        }
        let product = &name[..split_pos];
        let version = &name[split_pos..];
        // 只保留当前版(旧版跳过,由 old_versions 清)
        if is_current_version(product, version, app_dirs, &[]) {
            to_delete.push(cand.clone());
        }
    }
    to_delete
}

/// 构造 JetBrains app 目录列表(用于版本真值判定)。
fn jetbrains_app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // /Applications/<Product>.app
    if let Ok(rd) = fs::read_dir("/Applications") {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().map(|e| e == "app").unwrap_or(false) {
                dirs.push(p);
            }
        }
    }
    // ~/Applications/JetBrains Toolbox/<Product>.app
    if let Some(base) = directories::BaseDirs::new() {
        let toolbox = base.home_dir().join("Applications").join("JetBrains Toolbox");
        if toolbox.exists() {
            if let Ok(rd) = fs::read_dir(&toolbox) {
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.extension().map(|e| e == "app").unwrap_or(false) {
                        dirs.push(p);
                    }
                }
            }
        }
    }
    dirs
}

// ─────────────────────────── 隔离区 ───────────────────────────

/// 获取隔离区根目录:`data_local_dir/dev-cleaner/quarantine/`。
fn quarantine_root() -> Result<PathBuf, EngineError> {
    let base = directories::BaseDirs::new()
        .ok_or(EngineError::NoDataDir)?
        .data_local_dir()
        .to_path_buf();
    Ok(base.join("dev-cleaner").join("quarantine"))
}

/// 为本次 run 创建隔离区子目录。
pub fn quarantine_dir(run_id: &str) -> Result<PathBuf, EngineError> {
    let root = quarantine_root()?;
    let dir = root.join(run_id);
    fs::create_dir_all(&dir)
        .map_err(|e| EngineError::QuarantineSetup(format!("{}: {}", dir.display(), e)))?;
    Ok(dir)
}

/// 将原路径映射到隔离区路径。
fn trash_path_for(quarantine: &Path, original: &Path) -> PathBuf {
    // 用原路径的绝对形式做 hash-ish 映射:保留父目录结构扁平化
    // 简化:用文件名 + 随机后缀避免冲突
    let name = original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".to_string());
    let stamp = now_secs();
    quarantine.join(format!("{}-{}", name, stamp))
}

// ─────────────────────────── run_scan ───────────────────────────

/// 扫描:统计 size+count,不删,返回 ScanResult。
///
/// 对每条 rule:
/// 1. tier 过滤
/// 2. process_guard 检测(运行中 -> skipped++)
/// 3. 解析 target 候选
/// 4. PathGuardian 校验(失败 -> rejected++)
/// 5. 应用 retention
/// 6. 统计 size
pub fn run_scan(
    rules: &[Rule],
    guardian: &PathGuardian,
    tier_filter: Option<Tier>,
) -> Result<ScanResult, EngineError> {
    run_scan_with(rules, guardian, tier_filter, &jetbrains_app_dirs())
}

/// 扫描(可注入 app_dirs,测试 jetbrains 版本判定用)。
pub fn run_scan_with(
    rules: &[Rule],
    guardian: &PathGuardian,
    tier_filter: Option<Tier>,
    app_dirs: &[PathBuf],
) -> Result<ScanResult, EngineError> {
    let mut candidates = Vec::new();
    let mut skipped = 0u64;
    let mut rejected = 0u64;

    for rule in rules {
        if !tier_matches(rule.tier, tier_filter) {
            continue;
        }

        // Discovery tier 只扫描不删,仍统计候选
        // process_guard 检测
        if let Some(guard) = &rule.process_guard {
            if is_process_running(guard) {
                skipped += 1;
                continue;
            }
        }

        // 解析候选
        let raw = resolve_targets(rule);
        let to_delete = apply_retention_with(&raw, rule, app_dirs);

        // 校验 + 统计
        for path in to_delete {
            match guardian.validate_target(&path) {
                Ok(()) => {
                    let size = compute_size(&path);
                    candidates.push(Candidate {
                        path: path.clone(),
                        size,
                        rule_id: rule.id.clone(),
                        tier: tier_str(rule.tier).to_string(),
                    });
                }
                Err(e) => {
                    warn!(path = %path.display(), error = %e, "扫描:路径校验拒绝");
                    rejected += 1;
                }
            }
        }
    }

    // 构建摘要
    let mut summary = CleanSummary::new();
    summary.skipped = skipped;
    summary.rejected = rejected;
    for c in &candidates {
        summary.total_files += 1;
        summary.total_size += c.size;
        let t = summary.by_tier.entry(c.tier.clone()).or_insert((0, 0));
        t.0 += 1;
        t.1 += c.size;
    }

    Ok(ScanResult { summary, candidates })
}

// ─────────────────────────── run_clean ───────────────────────────

/// 清理:trash 到隔离区,写 manifest。
///
/// `confirm = true` 时交互确认;`confirm = false`(`--yes`)跳过。
/// 返回执行统计(用于退出码)。
pub fn run_clean(
    rules: &[Rule],
    guardian: &PathGuardian,
    tier_filter: Option<Tier>,
    manifest: &mut Manifest,
    confirm: bool,
) -> Result<ExecStats, EngineError> {
    // Discovery tier 不删(Tier::deletes()==false),clean 时过滤掉
    let cleanable_rules: Vec<&Rule> = rules
        .iter()
        .filter(|r| r.tier.deletes() && tier_matches(r.tier, tier_filter))
        .collect();

    // 对 cleanable_rules 跑 scan(但 scan 签名要 &[Rule],这里收集后再跑)
    let owned: Vec<Rule> = cleanable_rules.into_iter().cloned().collect();
    let scan = run_scan_with(&owned, guardian, tier_filter, &jetbrains_app_dirs())?;

    if scan.candidates.is_empty() {
        println!("无可清理项。");
        println!("{}", scan.summary.render_table());
        return Ok(ExecStats {
            skipped: scan.summary.skipped,
            rejected: scan.summary.rejected,
            ..Default::default()
        });
    }

    // 打印摘要
    println!("{}", scan.summary.render_table());
    println!("待清理: {} 项, {} 字节", scan.candidates.len(), scan.summary.total_size);

    if confirm {
        print!("确认清理? [y/N] ");
        io::stdout().flush().ok();
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        if !input.trim().eq_ignore_ascii_case("y") {
            return Err(EngineError::Cancelled);
        }
    }

    let quarantine = quarantine_dir(manifest.run_id())?;
    let now = now_secs();
    let mut stats = ExecStats {
        skipped: scan.summary.skipped,
        rejected: scan.summary.rejected,
        ..Default::default()
    };

    for cand in &scan.candidates {
        // 再次校验(scan 到 clean 间路径可能变化)
        if let Err(e) = guardian.validate_target(&cand.path) {
            warn!(path = %cand.path.display(), error = %e, "clean:路径校验拒绝");
            stats.rejected += 1;
            continue;
        }

        let trash_path = trash_path_for(&quarantine, &cand.path);

        // 同卷 rename(原子);跨卷 rename 失败 -> 跳过(v1 简化)
        match fs::rename(&cand.path, &trash_path) {
            Ok(()) => {
                let canonical = fs::canonicalize(&trash_path).unwrap_or_else(|_| trash_path.clone());

                let entry = ManifestEntry {
                    original: cand.path.clone(),
                    canonical,
                    size: cand.size,
                    sha256: None,
                    trash_path: trash_path.clone(),
                    rule_id: cand.rule_id.clone(),
                    tool: rule_tool_for(&owned, &cand.rule_id),
                    tier: cand.tier.clone(),
                    timestamp: now,
                    restored: false,
                    purged: false,
                };

                if let Err(e) = manifest.append(&entry) {
                    warn!(error = %e, "manifest 写入失败,回滚 rename");
                    // 回滚:把文件移回去
                    let _ = fs::rename(&trash_path, &cand.path);
                    continue;
                }

                stats.cleaned += 1;
                stats.cleaned_size += cand.size;
                info!(path = %cand.path.display(), size = cand.size, "已清理");
            }
            Err(e) => {
                warn!(
                    path = %cand.path.display(),
                    error = %e,
                    "rename 失败(可能跨卷),跳过"
                );
                stats.skipped += 1;
            }
        }
    }

    Ok(stats)
}

/// 查找 rule_id 对应的 tool 名。
fn rule_tool_for(rules: &[Rule], rule_id: &str) -> String {
    rules
        .iter()
        .find(|r| r.id == rule_id)
        .map(|r| r.tool.clone())
        .unwrap_or_else(|| "unknown".to_string())
}

// ─────────────────────────── run_restore ───────────────────────────

/// 还原:反向 rename(trash_path -> original),标记 restored。
///
/// `rule_filter` 可选过滤 rule_id。返回还原条数。
/// 使用默认 manifest 目录。
pub fn run_restore(run_id: &str, rule_filter: Option<&str>) -> Result<usize, EngineError> {
    let manifest = Manifest::open(run_id).map_err(|_| EngineError::RunNotFound(run_id.to_string()))?;
    run_restore_manifest(&manifest, rule_filter)
}

/// 还原(指定 manifest 目录,测试用)。
pub fn run_restore_in(
    run_id: &str,
    rule_filter: Option<&str>,
    dir: &Path,
) -> Result<usize, EngineError> {
    let manifest =
        Manifest::open_in(run_id, dir).map_err(|_| EngineError::RunNotFound(run_id.to_string()))?;
    run_restore_manifest(&manifest, rule_filter)
}

fn run_restore_manifest(manifest: &Manifest, rule_filter: Option<&str>) -> Result<usize, EngineError> {
    let (entries, _corrupt) = manifest.read_all();

    let mut count = 0usize;
    let mut manifest = manifest.clone();

    for entry in entries {
        if entry.restored || entry.purged {
            continue;
        }
        if let Some(filter) = rule_filter {
            if entry.rule_id != filter {
                continue;
            }
        }

        // 反向 rename
        match fs::rename(&entry.trash_path, &entry.original) {
            Ok(()) => {
                if let Err(e) = manifest.mark_restored(&entry.original) {
                    warn!(
                        original = %entry.original.display(),
                        error = %e,
                        "mark_restored 失败"
                    );
                }
                count += 1;
                info!(original = %entry.original.display(), "已还原");
            }
            Err(e) => {
                warn!(
                    trash = %entry.trash_path.display(),
                    original = %entry.original.display(),
                    error = %e,
                    "还原 rename 失败"
                );
            }
        }
    }

    Ok(count)
}

// ─────────────────────────── run_purge ───────────────────────────

/// Purge:物理删除隔离区中超期的条目(唯一物理删除路径)。
///
/// `retention_days` 默认 14 天。`confirm = true` 需二次确认。
/// 返回 purge 条数。使用默认 manifest 目录。
pub fn run_purge(
    run_id: &str,
    retention_days: u64,
    confirm: bool,
) -> Result<usize, EngineError> {
    let manifest = Manifest::open(run_id).map_err(|_| EngineError::RunNotFound(run_id.to_string()))?;
    run_purge_manifest(&manifest, retention_days, confirm)
}

/// Purge(指定 manifest 目录,测试用)。
pub fn run_purge_in(
    run_id: &str,
    retention_days: u64,
    confirm: bool,
    dir: &Path,
) -> Result<usize, EngineError> {
    let manifest =
        Manifest::open_in(run_id, dir).map_err(|_| EngineError::RunNotFound(run_id.to_string()))?;
    run_purge_manifest(&manifest, retention_days, confirm)
}

fn run_purge_manifest(
    manifest: &Manifest,
    retention_days: u64,
    confirm: bool,
) -> Result<usize, EngineError> {
    let (entries, _corrupt) = manifest.read_all();

    let now = now_secs();
    let to_purge: Vec<_> = entries
        .iter()
        .filter(|e| !e.purged && crate::core::manifest::should_purge(e, retention_days, now))
        .collect();

    if to_purge.is_empty() {
        println!("无可 purge 条目(均未超 {} 天)。", retention_days);
        return Ok(0);
    }

    let total_size: u64 = to_purge.iter().map(|e| e.size).sum();
    println!("待 purge: {} 项, {} 字节", to_purge.len(), total_size);
    println!("警告:purge 是物理删除,不可恢复!");

    if confirm {
        print!("确认 purge? 输入 yes 继续: ");
        io::stdout().flush().ok();
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        if input.trim() != "yes" {
            return Err(EngineError::Cancelled);
        }
    }

    let mut count = 0usize;
    let mut manifest = manifest.clone();

    for entry in to_purge {
        let result = if entry.trash_path.is_dir() {
            fs::remove_dir_all(&entry.trash_path)
        } else {
            fs::remove_file(&entry.trash_path)
        };

        match result {
            Ok(()) => {
                if let Err(e) = manifest.mark_purged(&entry.original) {
                    warn!(
                        original = %entry.original.display(),
                        error = %e,
                        "mark_purged 失败"
                    );
                }
                count += 1;
                info!(trash = %entry.trash_path.display(), "已 purge");
            }
            Err(e) => {
                warn!(
                    trash = %entry.trash_path.display(),
                    error = %e,
                    "purge 删除失败"
                );
            }
        }
    }

    Ok(count)
}

// ─────────────────────────── 规则合并(Phase 3) ───────────────────────────

/// 加载活跃规则:合并内置 `all_rules(dirs)` + config 中的 active 规则,按 id 去重。
///
/// 内置规则优先(同 id 时保留内置,跳过 config 重复)。
/// config 的 active 规则来自 `config approve-rule`(通常由 discovery 固化管道产生)。
pub fn load_active_rules(dirs: &directories::BaseDirs) -> Vec<Rule> {
    let built_in = all_rules(dirs);
    let config_rules = crate::config::Config::load()
        .map(|c| c.active_rules())
        .unwrap_or_default();
    merge_rules_dedup(built_in, config_rules)
}

/// 合并两组规则,按 id 去重(第一组优先,同 id 的第二组条目跳过)。
pub fn merge_rules_dedup(built_in: Vec<Rule>, config_rules: Vec<Rule>) -> Vec<Rule> {
    let mut rules = built_in;
    let mut seen: std::collections::HashSet<String> =
        rules.iter().map(|r| r.id.clone()).collect();
    for r in config_rules {
        if seen.insert(r.id.clone()) {
            rules.push(r);
        }
    }
    rules
}
