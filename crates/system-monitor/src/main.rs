#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod format;
mod monitor;

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use eframe::egui;
use egui_plot::{Line, Plot, PlotPoints};

use dev_cleaner::core::manifest::Manifest;
use dev_cleaner::core::path_guardian::PathGuardian;
use dev_cleaner::core::rule::Rule;
use dev_cleaner::core::tier::Tier;
use dev_cleaner::engine::{
    load_active_rules, run_clean, run_restore, run_scan, ExecStats, ScanResult,
};
use dev_cleaner::report::summary::CleanSummary;

use monitor::{Snapshot, SystemMonitor};

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const HISTORY_LEN: usize = 120;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 720.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Rust 系统监控",
        options,
        Box::new(|cc| {
            // 加载系统中文字体, egui 默认只内置拉丁字体, 中文会乱码。
            setup_cjk_fonts(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);

            // 在后台线程采集数据, 避免阻塞 UI。
            let ctx = cc.egui_ctx.clone();
            let (tx, rx) = mpsc::channel::<Snapshot>();
            thread::spawn(move || {
                let mut monitor = SystemMonitor::new();
                loop {
                    let snap = monitor.snapshot(true);
                    if tx.send(snap).is_err() {
                        break; // GUI 已关闭, 退出采集线程
                    }
                    ctx.request_repaint();
                    thread::sleep(REFRESH_INTERVAL);
                }
            });
            Ok(Box::new(MonitorApp::new(rx)))
        }),
    )
}

/// 加载系统 CJK 字体并注册到 egui, 解决中文乱码。
fn setup_cjk_fonts(ctx: &egui::Context) {
    // 尝试多个已知路径 (macOS / Linux / Windows)
    let candidates: &[&str] = &[
        // macOS - PingFang / STHeiti / Hiragino
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/Library/Fonts/Arial Unicode.ttf",
        // Linux - Noto / WenQuanYi
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/wqy-zenhei/wqy-zenhei.ttc",
        "/usr/share/fonts/wqy-microhei/wqy-microhei.ttc",
        // Windows - 微软雅黑 / 宋体
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];

    for path in candidates {
        if let Ok(data) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".to_owned(), egui::FontData::from_owned(data));
            // 插入到 Proportional 字体族最前面, 让中文字符优先匹配。
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                family.insert(0, "cjk".to_owned());
            }
            // Monospace 字体族也加上, 作为后备。
            if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                family.push("cjk".to_owned());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
    // 所有路径都找不到 CJK 字体时, 保持默认字体 (中文可能无法显示)。
}

/// 顶层 Tab 模式。
#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Monitor,
    Cleaner,
}

/// 清理面板的 Tier 过滤。
#[derive(Clone, Copy, PartialEq, Eq)]
enum TierFilter {
    All,
    Safe,
    Regenerable,
}

impl TierFilter {
    fn to_option(self) -> Option<Tier> {
        match self {
            TierFilter::All => None,
            TierFilter::Safe => Some(Tier::Safe),
            TierFilter::Regenerable => Some(Tier::Regenerable),
        }
    }

    fn label(self) -> &'static str {
        match self {
            TierFilter::All => "All",
            TierFilter::Safe => "Safe",
            TierFilter::Regenerable => "Regenerable",
        }
    }
}

/// 后台任务执行状态。
#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanerState {
    Idle,
    Scanning,
    Cleaning,
    Restoring,
}

/// 后台线程 -> UI 线程的消息。
enum BackgroundResult {
    Scan(Result<ScanResult, String>),
    Clean(Result<(CleanSummary, ExecStats, String), String>),
    Restore(Result<usize, String>),
}

/// 磁盘清理面板。
struct CleanerPanel {
    /// 启动时加载的活跃规则。
    rules: Vec<Rule>,
    /// 每条规则是否勾选。
    selected: Vec<bool>,
    tier_filter: TierFilter,
    state: CleanerState,
    /// 最近一次扫描结果。
    scan_result: Option<ScanResult>,
    /// 最近一次清理摘要。
    last_summary: Option<CleanSummary>,
    /// 最近一次清理执行统计。
    last_stats: Option<ExecStats>,
    /// 最近一次清理 run-id(用于还原)。
    last_run_id: Option<String>,
    /// 还原区输入的 run-id。
    restore_run_id: String,
    /// 待显示的错误信息。
    error: Option<String>,
    /// 待显示的提示信息。
    info: Option<String>,
    /// 是否显示清理确认对话框。
    confirm_clean: bool,
    /// 后台结果 channel。
    bg_rx: Option<mpsc::Receiver<BackgroundResult>>,
}

impl CleanerPanel {
    fn new() -> Self {
        let rules = directories::BaseDirs::new()
            .map(|dirs| load_active_rules(&dirs))
            .unwrap_or_default();
        let n = rules.len();
        Self {
            rules,
            selected: vec![true; n],
            tier_filter: TierFilter::All,
            state: CleanerState::Idle,
            scan_result: None,
            last_summary: None,
            last_stats: None,
            last_run_id: None,
            restore_run_id: String::new(),
            error: None,
            info: None,
            confirm_clean: false,
            bg_rx: None,
        }
    }

    /// 取勾选的规则副本。
    fn selected_rules(&self) -> Vec<Rule> {
        self.rules
            .iter()
            .zip(self.selected.iter())
            .filter(|(_, &sel)| sel)
            .map(|(r, _)| r.clone())
            .collect()
    }

    /// 轮询后台 channel, 收到结果更新状态。
    fn poll_background(&mut self) {
        if let Some(rx) = &self.bg_rx {
            if let Ok(result) = rx.try_recv() {
                match result {
                    BackgroundResult::Scan(res) => match res {
                        Ok(sr) => {
                            self.info = Some(format!(
                                "扫描完成: {} 项, {} (跳过 {} 拒绝 {})",
                                sr.summary.total_files,
                                format::bytes(sr.summary.total_size),
                                sr.summary.skipped,
                                sr.summary.rejected
                            ));
                            self.scan_result = Some(sr);
                            self.state = CleanerState::Idle;
                        }
                        Err(e) => {
                            self.error = Some(e);
                            self.state = CleanerState::Idle;
                        }
                    },
                    BackgroundResult::Clean(res) => match res {
                        Ok((summary, stats, run_id)) => {
                            self.info = Some(format!(
                                "清理完成: {} 项, {} (跳过 {} 拒绝 {})",
                                stats.cleaned,
                                format::bytes(stats.cleaned_size),
                                stats.skipped,
                                stats.rejected
                            ));
                            self.last_summary = Some(summary);
                            self.last_stats = Some(stats);
                            self.last_run_id = Some(run_id);
                            self.scan_result = None;
                            self.state = CleanerState::Idle;
                        }
                        Err(e) => {
                            self.error = Some(e);
                            self.state = CleanerState::Idle;
                        }
                    },
                    BackgroundResult::Restore(res) => match res {
                        Ok(n) => {
                            self.info = Some(format!("已还原 {} 项", n));
                            self.state = CleanerState::Idle;
                        }
                        Err(e) => {
                            self.error = Some(e);
                            self.state = CleanerState::Idle;
                        }
                    },
                }
                self.bg_rx = None;
            }
        }
    }

    /// 渲染清理面板。
    fn render(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.poll_background();

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                section_heading(ui, "磁盘清理");
                ui.label(
                    egui::RichText::new(
                        "基于 dev-cleaner:trash-only 可逆清理, 6 步路径防御, manifest 审计。",
                    )
                    .weak()
                    .small(),
                );
                ui.add_space(4.0);

                // 状态 / 错误提示
                if self.state != CleanerState::Idle {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(match self.state {
                            CleanerState::Scanning => "扫描中…",
                            CleanerState::Cleaning => "清理中…",
                            CleanerState::Restoring => "还原中…",
                            CleanerState::Idle => "",
                        });
                    });
                    ui.add_space(4.0);
                }
                if let Some(err) = &self.error {
                    ui.colored_label(egui::Color32::from_rgb(235, 80, 80), format!("错误: {}", err));
                    self.error = None;
                }
                if let Some(info) = &self.info {
                    ui.colored_label(egui::Color32::from_rgb(90, 200, 100), info);
                    self.info = None;
                }

                self.render_rules(ui);
                ui.add_space(6.0);
                self.render_actions(ui, ctx);
                ui.add_space(6.0);
                self.render_candidates(ui);
                ui.add_space(6.0);
                self.render_restore(ui, ctx);
                ui.add_space(6.0);
                self.render_report(ui);
            });
    }

    /// 规则列表 + tier 过滤。
    fn render_rules(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, "规则列表");
        ui.horizontal(|ui| {
            ui.label("Tier 过滤:");
            egui::ComboBox::from_id_salt("tier_filter_combo")
                .selected_text(self.tier_filter.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.tier_filter, TierFilter::All, "All");
                    ui.selectable_value(&mut self.tier_filter, TierFilter::Safe, "Safe");
                    ui.selectable_value(
                        &mut self.tier_filter,
                        TierFilter::Regenerable,
                        "Regenerable",
                    );
                });
            ui.separator();
            if ui.button("全选").clicked() {
                for s in &mut self.selected {
                    *s = true;
                }
            }
            if ui.button("全不选").clicked() {
                for s in &mut self.selected {
                    *s = false;
                }
            }
            ui.label(format!("共 {} 条规则", self.rules.len()));
        });

        egui::Grid::new("rules_grid")
            .num_columns(6)
            .spacing([12.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("勾选").weak());
                ui.label(egui::RichText::new("ID").weak());
                ui.label(egui::RichText::new("工具").weak());
                ui.label(egui::RichText::new("Tier").weak());
                ui.label(egui::RichText::new("可逆").weak());
                ui.label(egui::RichText::new("Target").weak());
                ui.end_row();

                for (i, rule) in self.rules.iter().enumerate() {
                    // tier 过滤: All 显示全部, 否则只显示匹配 tier
                    let tier_opt = self.tier_filter.to_option();
                    if let Some(t) = tier_opt {
                        if rule.tier != t {
                            continue;
                        }
                    }

                    ui.checkbox(&mut self.selected[i], "");
                    ui.label(&rule.id);
                    ui.label(&rule.tool);
                    ui.label(tier_label(rule.tier));
                    ui.label(if rule.reversible { "是" } else { "否" });
                    ui.label(
                        egui::RichText::new(target_brief(&rule.target))
                            .weak()
                            .small(),
                    );
                    ui.end_row();
                }
            });
    }

    /// 扫描 / 清理按钮 + 确认对话框。
    fn render_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section_heading(ui, "操作");
        let idle = self.state == CleanerState::Idle;
        ui.horizontal(|ui| {
            if ui.add_enabled(idle, egui::Button::new("扫描")).clicked() {
                self.start_scan(ctx);
            }
            if ui.add_enabled(idle, egui::Button::new("清理")).clicked() {
                self.confirm_clean = true;
            }
        });

        // 确认对话框
        if self.confirm_clean {
            let count = self
                .scan_result
                .as_ref()
                .map(|sr| sr.summary.total_files)
                .unwrap_or(0);
            let size = self
                .scan_result
                .as_ref()
                .map(|sr| format::bytes(sr.summary.total_size))
                .unwrap_or_else(|| "未知".to_string());
            ui.add_space(4.0);
            ui.colored_label(
                egui::Color32::from_rgb(235, 180, 60),
                format!("确认清理? 将删除 {} 项, 共 {} (移至隔离区, 可还原)", count, size),
            );
            ui.horizontal(|ui| {
                if ui.button("确认清理").clicked() {
                    self.confirm_clean = false;
                    self.start_clean(ctx);
                }
                if ui.button("取消").clicked() {
                    self.confirm_clean = false;
                }
            });
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        let rules = self.selected_rules();
        if rules.is_empty() {
            self.error = Some("未勾选任何规则".into());
            return;
        }
        let tier = self.tier_filter.to_option();
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        self.state = CleanerState::Scanning;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = scan_background(rules, tier);
            let _ = tx.send(BackgroundResult::Scan(result));
            ctx.request_repaint();
        });
    }

    fn start_clean(&mut self, ctx: &egui::Context) {
        let rules = self.selected_rules();
        if rules.is_empty() {
            self.error = Some("未勾选任何规则".into());
            return;
        }
        let tier = self.tier_filter.to_option();
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        self.state = CleanerState::Cleaning;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = clean_background(rules, tier);
            let _ = tx.send(BackgroundResult::Clean(result));
            ctx.request_repaint();
        });
    }

    /// 候选列表(扫描结果)。
    fn render_candidates(&self, ui: &mut egui::Ui) {
        let Some(sr) = &self.scan_result else {
            return;
        };
        section_heading(ui, &format!(
            "扫描候选: {} 项, {} (跳过 {} 拒绝 {})",
            sr.summary.total_files,
            format::bytes(sr.summary.total_size),
            sr.summary.skipped,
            sr.summary.rejected
        ));
        egui::Grid::new("candidates_grid")
            .num_columns(4)
            .spacing([12.0, 3.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("路径").weak());
                ui.label(egui::RichText::new("大小").weak());
                ui.label(egui::RichText::new("Tier").weak());
                ui.label(egui::RichText::new("规则").weak());
                ui.end_row();
                for c in &sr.candidates {
                    ui.label(
                        egui::RichText::new(c.path.display().to_string())
                            .small()
                            .monospace(),
                    );
                    ui.label(format::bytes(c.size));
                    ui.label(&c.tier);
                    ui.label(&c.rule_id);
                    ui.end_row();
                }
            });
    }

    /// 还原区。
    fn render_restore(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section_heading(ui, "还原");
        ui.horizontal(|ui| {
            ui.label("Run ID:");
            ui.text_edit_singleline(&mut self.restore_run_id);
            let idle = self.state == CleanerState::Idle;
            if ui.add_enabled(idle, egui::Button::new("还原")).clicked() {
                let run_id = self.restore_run_id.trim().to_string();
                if run_id.is_empty() {
                    self.error = Some("请输入 run-id".into());
                } else {
                    self.start_restore(ctx, run_id);
                }
            }
            if let Some(rid) = &self.last_run_id {
                if ui.button("填入上次 run-id").clicked() {
                    self.restore_run_id = rid.clone();
                }
            }
        });
    }

    fn start_restore(&mut self, ctx: &egui::Context, run_id: String) {
        let (tx, rx) = mpsc::channel();
        self.bg_rx = Some(rx);
        self.state = CleanerState::Restoring;
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = restore_background(run_id);
            let _ = tx.send(BackgroundResult::Restore(result));
            ctx.request_repaint();
        });
    }

    /// 报告区:最近一次清理摘要。
    fn render_report(&self, ui: &mut egui::Ui) {
        let Some(summary) = &self.last_summary else {
            return;
        };
        section_heading(ui, "清理报告");
        ui.horizontal(|ui| {
            ui.label(format!("总文件: {}", summary.total_files));
            ui.label(format!("总大小: {}", format::bytes(summary.total_size)));
            ui.label(format!("跳过: {}", summary.skipped));
            ui.label(format!("拒绝: {}", summary.rejected));
        });
        // 按 tier
        ui.add_space(2.0);
        ui.label(egui::RichText::new("按 Tier:").strong());
        egui::Grid::new("report_tier_grid")
            .num_columns(3)
            .spacing([20.0, 3.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label("Tier");
                ui.label("数量");
                ui.label("大小");
                ui.end_row();
                let mut tiers: Vec<_> = summary.by_tier.iter().collect();
                tiers.sort_by(|a, b| a.0.cmp(b.0));
                for (tier, (cnt, sz)) in tiers {
                    ui.label(tier);
                    ui.label(cnt.to_string());
                    ui.label(format::bytes(*sz));
                    ui.end_row();
                }
            });
        // 按 tool
        ui.add_space(2.0);
        ui.label(egui::RichText::new("按工具:").strong());
        egui::Grid::new("report_tool_grid")
            .num_columns(3)
            .spacing([20.0, 3.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label("工具");
                ui.label("数量");
                ui.label("大小");
                ui.end_row();
                let mut tools: Vec<_> = summary.by_tool.iter().collect();
                tools.sort_by(|a, b| a.0.cmp(b.0));
                for (tool, (cnt, sz)) in tools {
                    ui.label(tool);
                    ui.label(cnt.to_string());
                    ui.label(format::bytes(*sz));
                    ui.end_row();
                }
            });
    }
}

// ── 后台执行(逐规则构造 guardian, 避免单规则 root 问题阻塞全部)──

fn scan_background(rules: Vec<Rule>, tier: Option<Tier>) -> Result<ScanResult, String> {
    let mut all_candidates = Vec::new();
    let mut total_skipped = 0u64;
    let mut total_rejected = 0u64;
    let mut errors: Vec<String> = Vec::new();

    for rule in &rules {
        match PathGuardian::new(rule.allowed_roots.clone()) {
            Ok(guardian) => match run_scan(std::slice::from_ref(rule), &guardian, tier) {
                Ok(sr) => {
                    total_skipped += sr.summary.skipped;
                    total_rejected += sr.summary.rejected;
                    all_candidates.extend(sr.candidates);
                }
                Err(e) => errors.push(format!("{}: {}", rule.id, e)),
            },
            Err(e) => errors.push(format!("{}: guardian: {}", rule.id, e)),
        }
    }

    let mut summary = CleanSummary::new();
    summary.skipped = total_skipped;
    summary.rejected = total_rejected;
    for c in &all_candidates {
        summary.total_files += 1;
        summary.total_size += c.size;
        let t = summary.by_tier.entry(c.tier.clone()).or_insert((0, 0));
        t.0 += 1;
        t.1 += c.size;
    }

    if all_candidates.is_empty() && !errors.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(ScanResult {
        summary,
        candidates: all_candidates,
    })
}

fn clean_background(rules: Vec<Rule>, tier: Option<Tier>) -> Result<(CleanSummary, ExecStats, String), String> {
    let mut manifest = Manifest::new_run().map_err(|e| e.to_string())?;
    let run_id = manifest.run_id().to_string();
    let mut total = ExecStats::default();

    for rule in &rules {
        // Discovery tier 不删
        if !rule.tier.deletes() {
            continue;
        }
        match PathGuardian::new(rule.allowed_roots.clone()) {
            Ok(guardian) => {
                match run_clean(std::slice::from_ref(rule), &guardian, tier, &mut manifest, false) {
                    Ok(stats) => {
                        total.cleaned += stats.cleaned;
                        total.cleaned_size += stats.cleaned_size;
                        total.skipped += stats.skipped;
                        total.rejected += stats.rejected;
                    }
                    Err(e) => {
                        // 单条规则失败不阻塞其余
                        eprintln!("rule {} clean failed: {}", rule.id, e);
                    }
                }
            }
            Err(e) => eprintln!("rule {} guardian failed: {}", rule.id, e),
        }
    }

    let (entries, _) = manifest.read_all();
    let summary = CleanSummary::from_entries(&entries);
    Ok((summary, total, run_id))
}

fn restore_background(run_id: String) -> Result<usize, String> {
    run_restore(&run_id, None).map_err(|e| e.to_string())
}

fn tier_label(t: Tier) -> &'static str {
    match t {
        Tier::Safe => "safe",
        Tier::Regenerable => "regenerable",
        Tier::Discovery => "discovery",
    }
}

fn target_brief(target: &dev_cleaner::core::rule::TargetSpec) -> String {
    use dev_cleaner::core::rule::TargetSpec;
    match target {
        TargetSpec::Glob { pattern } => format!("glob: {}", pattern),
        TargetSpec::BundleId { id } => format!("bundle: {}", id),
        TargetSpec::Path { path } => format!("path: {}", path.display()),
    }
}

/// 进程列表排序键。
#[derive(Clone, Copy, PartialEq)]
enum ProcSort {
    Cpu,
    Memory,
    Pid,
    Name,
}

struct MonitorApp {
    rx: mpsc::Receiver<Snapshot>,
    snapshot: Option<Snapshot>,
    tick: f64,
    cpu_history: Vec<[f64; 2]>,
    mem_history: Vec<[f64; 2]>,
    net_rx_history: Vec<[f64; 2]>,
    net_tx_history: Vec<[f64; 2]>,
    proc_sort: ProcSort,
    proc_desc: bool,
    mode: AppMode,
    cleaner: CleanerPanel,
}

impl MonitorApp {
    fn new(rx: mpsc::Receiver<Snapshot>) -> Self {
        Self {
            rx,
            snapshot: None,
            tick: 0.0,
            cpu_history: Vec::new(),
            mem_history: Vec::new(),
            net_rx_history: Vec::new(),
            net_tx_history: Vec::new(),
            proc_sort: ProcSort::Cpu,
            proc_desc: true,
            mode: AppMode::Monitor,
            cleaner: CleanerPanel::new(),
        }
    }

    /// 从后台线程读取最新快照并更新历史数据。
    fn poll(&mut self) {
        while let Ok(snap) = self.rx.try_recv() {
            self.tick += 1.0;
            let t = self.tick;
            push_capped(&mut self.cpu_history, [t, snap.global_cpu_usage as f64]);
            push_capped(&mut self.mem_history, [t, snap.memory.percent as f64]);
            push_capped(&mut self.net_rx_history, [t, snap.net_rx_rate]);
            push_capped(&mut self.net_tx_history, [t, snap.net_tx_rate]);
            self.snapshot = Some(snap);
        }
    }
}

fn push_capped(buf: &mut Vec<[f64; 2]>, point: [f64; 2]) {
    buf.push(point);
    if buf.len() > HISTORY_LEN {
        buf.remove(0);
    }
}

/// 根据使用率返回颜色。
fn usage_color(percent: f32) -> egui::Color32 {
    if percent >= 90.0 {
        egui::Color32::from_rgb(235, 80, 80)
    } else if percent >= 70.0 {
        egui::Color32::from_rgb(235, 180, 60)
    } else if percent >= 40.0 {
        egui::Color32::from_rgb(90, 200, 100)
    } else {
        egui::Color32::from_rgb(80, 160, 240)
    }
}

fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
}

impl eframe::App for MonitorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        // 兜底重绘, 确保即使后台信号丢失也能持续更新。
        ctx.request_repaint_after(Duration::from_millis(500));

        // 顶部标题栏 + Tab 切换
        egui::TopBottomPanel::top("title_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Rust 系统监控").strong().size(18.0));
                ui.separator();
                // Tab 按钮(图标 + 文字)
                ui.add(
                    egui::Image::from_bytes("bytes://monitor.svg", include_bytes!("../resources/monitor.svg"))
                        .fit_to_exact_size([18.0, 18.0].into()),
                );
                if ui
                    .selectable_label(self.mode == AppMode::Monitor, "监控")
                    .clicked()
                {
                    self.mode = AppMode::Monitor;
                }
                ui.add(
                    egui::Image::from_bytes("bytes://cleaner.svg", include_bytes!("../resources/cleaner.svg"))
                        .fit_to_exact_size([18.0, 18.0].into()),
                );
                if ui
                    .selectable_label(self.mode == AppMode::Cleaner, "磁盘清理")
                    .clicked()
                {
                    self.mode = AppMode::Cleaner;
                }
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| match &self.snapshot {
                        Some(s) => {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} cores · tick {}",
                                    s.overview.host,
                                    s.cpus.len(),
                                    self.tick as u32
                                ))
                                .weak(),
                            );
                        }
                        None => {
                            ui.label(egui::RichText::new("正在采集…").weak());
                        }
                    },
                );
            });
            ui.add_space(4.0);
        });

        // 主内容区: 根据 Tab 切换
        let mode = self.mode;
        egui::CentralPanel::default().show(ctx, |ui| match mode {
            AppMode::Monitor => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // 先 clone 快照, 避免不可变借用与 render_processes 的可变借用冲突。
                        if let Some(snap) = self.snapshot.clone() {
                            self.render_system(ui, &snap);
                            self.render_cpu(ui, &snap);
                            self.render_memory(ui, &snap);
                            self.render_disks(ui, &snap);
                            self.render_network(ui, &snap);
                            self.render_temps(ui, &snap);
                            self.render_processes(ui, &snap);
                        } else {
                            ui.vertical_centered(|ui| {
                                ui.add_space(100.0);
                                ui.label(egui::RichText::new("正在采集系统信息…").size(20.0));
                                ui.add_space(12.0);
                                ui.spinner();
                            });
                        }
                    });
            }
            AppMode::Cleaner => {
                self.cleaner.render(ui, ctx);
            }
        });
    }
}

// ── 各区块渲染 ──────────────────────────────────────────────

impl MonitorApp {
    fn render_system(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        section_heading(ui, "系统");
        egui::Grid::new("sys_grid")
            .num_columns(2)
            .spacing([60.0, 4.0])
            .show(ui, |ui| {
                ui.label("主机名");
                ui.label(&snap.overview.host);
                ui.end_row();
                ui.label("操作系统");
                ui.label(format!(
                    "{} {} ({})",
                    snap.overview.name, snap.overview.os_version, snap.overview.kernel
                ));
                ui.end_row();
                ui.label("运行时长");
                ui.label(format::duration(snap.overview.uptime));
                ui.end_row();
                ui.label("启动时间");
                ui.label(&snap.overview.boot_time);
                ui.end_row();
            });
    }

    fn render_cpu(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        section_heading(ui, "CPU");
        // 总体使用率进度条
        ui.horizontal(|ui| {
            ui.label("总体");
            ui.add(
                egui::ProgressBar::new(snap.global_cpu_usage / 100.0)
                    .fill(usage_color(snap.global_cpu_usage))
                    .text(format!("{:.1}%", snap.global_cpu_usage)),
            );
        });
        // 使用率曲线
        let points = PlotPoints::from(self.cpu_history.clone());
        Plot::new("cpu_plot")
            .height(140.0)
            .include_y(0.0)
            .include_y(100.0)
            .show(ui, |plot_ui| {
                plot_ui.line(
                    Line::new(points)
                        .name("CPU %")
                        .color(usage_color(snap.global_cpu_usage)),
                );
            });
        // 每核心使用率
        ui.add_space(2.0);
        egui::Grid::new("cpu_cores")
            .num_columns(5)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for (i, cpu) in snap.cpus.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("#{i}"));
                        ui.add(
                            egui::ProgressBar::new(cpu.usage / 100.0)
                                .desired_width(80.0)
                                .fill(usage_color(cpu.usage))
                                .text(format!("{:.0}%", cpu.usage)),
                        );
                    });
                    if (i + 1) % 5 == 0 {
                        ui.end_row();
                    }
                }
            });
    }

    fn render_memory(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        section_heading(ui, "内存");
        // RAM
        ui.horizontal(|ui| {
            ui.label("内存");
            ui.add(
                egui::ProgressBar::new(snap.memory.percent / 100.0)
                    .fill(usage_color(snap.memory.percent))
                    .text(format!(
                        "{} / {} ({:.1}%)",
                        format::bytes(snap.memory.used),
                        format::bytes(snap.memory.total),
                        snap.memory.percent
                    )),
            );
        });
        // Swap
        if snap.memory.swap_total > 0 {
            ui.horizontal(|ui| {
                ui.label("交换");
                ui.add(
                    egui::ProgressBar::new(snap.memory.swap_percent / 100.0)
                        .fill(usage_color(snap.memory.swap_percent))
                        .text(format!(
                            "{} / {} ({:.1}%)",
                            format::bytes(snap.memory.swap_used),
                            format::bytes(snap.memory.swap_total),
                            snap.memory.swap_percent
                        )),
                );
            });
        }
        // 内存曲线
        let points = PlotPoints::from(self.mem_history.clone());
        Plot::new("mem_plot")
            .height(100.0)
            .include_y(0.0)
            .include_y(100.0)
            .show(ui, |plot_ui| {
                plot_ui.line(
                    Line::new(points)
                        .name("内存 %")
                        .color(egui::Color32::from_rgb(180, 120, 240)),
                );
            });
    }

    fn render_disks(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        if snap.disks.is_empty() {
            return;
        }
        section_heading(ui, "磁盘");
        for d in &snap.disks {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{} ({})", d.mount_point, d.fs_type)).monospace(),
                );
                ui.add(
                    egui::ProgressBar::new(d.percent / 100.0)
                        .fill(usage_color(d.percent))
                        .text(format!(
                            "{} / {} ({:.1}%)",
                            format::bytes(d.total - d.available),
                            format::bytes(d.total),
                            d.percent
                        )),
                );
            });
        }
    }

    fn render_network(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        section_heading(ui, "网络");
        // 速率曲线 (下行 + 上行)
        let rx_points = PlotPoints::from(self.net_rx_history.clone());
        let tx_points = PlotPoints::from(self.net_tx_history.clone());
        Plot::new("net_plot").height(120.0).show(ui, |plot_ui| {
            plot_ui.line(
                Line::new(rx_points)
                    .name("↓ 下行")
                    .color(egui::Color32::from_rgb(80, 200, 120)),
            );
            plot_ui.line(
                Line::new(tx_points)
                    .name("↑ 上行")
                    .color(egui::Color32::from_rgb(80, 160, 240)),
            );
        });
        ui.add_space(2.0);
        // 当前总速率
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "当前 ↓ {}  ↑ {}",
                    format::rate(snap.net_rx_rate as u64),
                    format::rate(snap.net_tx_rate as u64)
                ))
                .strong(),
            );
        });
        // 接口列表
        egui::Grid::new("net_grid")
            .num_columns(4)
            .spacing([20.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("接口").weak());
                ui.label(egui::RichText::new("MAC").weak());
                ui.label(egui::RichText::new("累计下行").weak());
                ui.label(egui::RichText::new("累计上行").weak());
                ui.end_row();
                for n in &snap.networks {
                    ui.label(&n.name);
                    ui.label(n.mac.as_deref().unwrap_or("-"));
                    ui.label(format::bytes(n.received));
                    ui.label(format::bytes(n.transmitted));
                    ui.end_row();
                }
            });
    }

    fn render_temps(&self, ui: &mut egui::Ui, snap: &Snapshot) {
        if snap.temperatures.is_empty() {
            return;
        }
        section_heading(ui, "温度");
        egui::Grid::new("temp_grid")
            .num_columns(3)
            .spacing([40.0, 3.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("传感器").weak());
                ui.label(egui::RichText::new("温度").weak());
                ui.label(egui::RichText::new("阈值").weak());
                ui.end_row();
                for t in &snap.temperatures {
                    ui.label(&t.label);
                    let color = if t.critical.map_or(false, |c| t.temperature >= c) {
                        egui::Color32::from_rgb(235, 80, 80)
                    } else if t.max.map_or(false, |m| t.temperature >= m) {
                        egui::Color32::from_rgb(235, 180, 60)
                    } else {
                        egui::Color32::from_rgb(90, 200, 100)
                    };
                    ui.label(egui::RichText::new(format!("{:.1}°C", t.temperature)).color(color));
                    let limit = match (t.max, t.critical) {
                        (Some(m), Some(c)) => format!("max {:.0}° / crit {:.0}°", m, c),
                        (Some(m), None) => format!("max {:.0}°", m),
                        (None, Some(c)) => format!("crit {:.0}°", c),
                        (None, None) => "-".into(),
                    };
                    ui.label(egui::RichText::new(limit).weak());
                    ui.end_row();
                }
            });
    }

    fn render_processes(&mut self, ui: &mut egui::Ui, snap: &Snapshot) {
        section_heading(ui, "进程 Top 10");
        // 排序后的进程副本
        let mut procs = snap.top_processes.clone();
        let desc = self.proc_desc;
        match self.proc_sort {
            ProcSort::Cpu => procs.sort_by(|a, b| {
                a.cpu_usage
                    .partial_cmp(&b.cpu_usage)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            ProcSort::Memory => procs.sort_by(|a, b| a.memory.cmp(&b.memory)),
            ProcSort::Pid => procs.sort_by(|a, b| a.pid.cmp(&b.pid)),
            ProcSort::Name => procs.sort_by(|a, b| a.name.cmp(&b.name)),
        }
        if desc {
            procs.reverse();
        }

        let arrow_str = |key: ProcSort| -> &str {
            if self.proc_sort == key {
                if desc {
                    " ▼"
                } else {
                    " ▲"
                }
            } else {
                ""
            }
        };
        // 预先计算标签字符串, 避免闭包借用与网格闭包的可变借用冲突。
        let cpu_label = format!("CPU{}", arrow_str(ProcSort::Cpu));
        let mem_label = format!("内存{}", arrow_str(ProcSort::Memory));

        egui::Grid::new("proc_grid")
            .num_columns(6)
            .spacing([16.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                // 可点击的列标题
                sort_header(
                    ui,
                    "PID",
                    ProcSort::Pid,
                    &mut self.proc_sort,
                    &mut self.proc_desc,
                );
                sort_header(
                    ui,
                    "名称",
                    ProcSort::Name,
                    &mut self.proc_sort,
                    &mut self.proc_desc,
                );
                sort_header(
                    ui,
                    "用户",
                    ProcSort::Name,
                    &mut self.proc_sort,
                    &mut self.proc_desc,
                );
                sort_header(
                    ui,
                    cpu_label,
                    ProcSort::Cpu,
                    &mut self.proc_sort,
                    &mut self.proc_desc,
                );
                sort_header(
                    ui,
                    mem_label,
                    ProcSort::Memory,
                    &mut self.proc_sort,
                    &mut self.proc_desc,
                );
                ui.label(egui::RichText::new("命令").weak());
                ui.end_row();

                for p in &procs {
                    ui.label(format!("{}", p.pid));
                    ui.label(truncate_str(&p.name, 20));
                    ui.label(p.user.as_deref().unwrap_or("-"));
                    ui.label(format!("{:.1}%", p.cpu_usage));
                    ui.label(format::bytes(p.memory));
                    ui.label(
                        egui::RichText::new(truncate_str(&p.command, 50))
                            .weak()
                            .small(),
                    );
                    ui.end_row();
                }
            });
    }
}

/// 渲染可点击排序的列标题。
fn sort_header(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    key: ProcSort,
    sort: &mut ProcSort,
    desc: &mut bool,
) {
    let text = label.into();
    let btn = egui::RichText::new(text).weak();
    if ui.button(btn).clicked() {
        if *sort == key {
            *desc = !*desc;
        } else {
            *sort = key;
            *desc = true;
        }
    }
}

fn truncate_str(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}
