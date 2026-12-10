# dev-cleaner — Rust 磁盘清理工具规划

> **状态: `pending approval`**(ralplan 共识已达成:Planner → Architect → Critic,deliberate 模式)
> 未获明确执行批准前,不创建源码、不执行清理、不调度执行 skill。

---

## 0. 背景与目标

开发一个 Rust 磁盘清理程序,清理 claude / codex / omc / datagrip / intellij / zed / ccswitch 等工具更新后遗留的**缓存、历史版本、遗留文件**。

核心诉求:
- **安全第一**:删除时必须确保所在目录位置正确,防误删(用户明确强调)
- **持续演进**:长期项目,清理规则越来越完整
- **清理报告**:含删除文件数量、大小
- **后期**:增加磁盘监控

deliberate 模式触发原因:涉及文件删除(破坏性操作)。

---

## 1. 本机实测证据(darwin / macOS)

> 以下为制定规则的事实依据,非估算。

| 工具 | 位置 | 体积 | 可清理点 |
|---|---|---|---|
| Claude Code | `~/.claude` | 473M | projects(会话)252M/64会话、plugins 190M、file-history 18M、telemetry 8.2M、paste-cache、omc旧版缓存 |
| Codex | `~/.codex` | 172M | **logs_2.sqlite 80M**、sessions 9.4M、shell_snapshots 1.3M、state WAL 2M |
| OMC | `~/.claude/plugins/cache/omc/` | 47M | 更新累积的旧版本目录(当前仅1版) |
| **JetBrains(重灾区)** | `~/Library/Caches/JetBrains` | **~20G** | IntelliJIdea2026.1 7.7G、2026.2 4.6G、**2025.3旧版残留 3.9G**;DataGrip2026.1 1.5G、**2025.3旧版 1.0G**、2026.2 501M;acp-agents 989M |
| JetBrains 日志 | `~/Library/Logs/JetBrains` | ~1.3G | IntelliJIdea2026.1 728M、DataGrip2026.1 231M、2026.2 228M/107M |
| JetBrains 配置 | `~/Library/Application Support/JetBrains` | 多版本并存 | 2026.1、2026.2、(2025.3 旧版可能残留) |
| Zed | `~/Library/Application Support/Zed` | 671M | languages 419M、node 166M、extensions 60M、hang_traces |
| ccswitch | `~/Library/{WebKit,Application Support,Caches}/com.ccswitch.desktop` | 小 | 标准沙盒应用位置 |

**当前已装版本**:`/Applications/DataGrip.app`、`/Applications/IntelliJ IDEA.app`(即 2026.x 为当前版,2025.3 为可清理旧版残留 ≈ 5G)。

**用户没想到的额外缓存(后续规则)**:
| 缓存 | 体积 |
|---|---|
| npm `~/.npm` | **2.1G** |
| Go `~/go` + go-build | 1.4G + 680M |
| Homebrew `~/Library/Caches/Homebrew` | 780M |
| Cargo `~/.cargo/registry` | 196M |
| pip `~/Library/Caches/pip` | 30M |

---

## 2. RALPLAN-DR Summary

### 原则 Principles
- **P1 安全第一**:删除前 6 步纵深防御校验路径(非 canonicalize 单层);`scan` 默认 dry-run;不跨目录。
- **P2 证据驱动**:规则驱动,非启发式;Discovery 仅建议,固化入规则后才删。
- **P3 可逆与可审计**:可逆是默认且**不可关闭**(trash-only,无 `--no-trash`);manifest + restore + 隔离区保留期。
- **P4 可扩展**:规则化 `ToolPaths` trait;Discovery→固化管道补足"越来越完整"。
- **P5 运行时安全**:锁文件优先(flock)+ 整目录原子 rename,非 psutil 点检查。

### 决策驱动 Drivers
1. **删除安全性**(最高,承重原则)
2. **清理覆盖率**
3. **可维护性 / 可扩展**

### 可行方案
- **方案 A(采用)**:三层 Tier 规则驱动 + 纵深路径安全 + trash 默认。
  - pros:安全、可逆、可审计、可扩展
  - cons:规则维护成本;regenerable 层回收有重建成本(已知情化)
- **方案 B(拒绝)**:启发式自动删。误删风险高,违反 P2。
- **方案 C(部分采用)**:Discovery 模式作为 A 的补充(候选生成器),不作为独立方案。

公平性说明:B 覆盖率高但安全不可接受(deliberate 模式下否决);C 的 Discovery 嫁接到 A,不破 P2。

---

## 3. ADR(Architecture Decision Record)

**Decision**:采用三层 Tier 规则驱动架构 + 6 步纵深路径安全 + trash-only 可逆默认 + flock/原子rename 进程安全。

**Drivers**:删除安全是承重需求;用户明确要求"确保目录位置正确";长期演进需要可扩展规则模型。

**Alternatives considered**:
- 启发式自动删:误删风险,否决。
- canonicalize 单层路径校验:macOS firmlink/容器/挂载点逃逸,否决(改 6 步纵深)。
- 可逆作为可选模式:会被关闭,违反 P3,否决(改默认不可关闭)。
- psutil 点检查进程:TOCTOU 竞态,否决(改锁文件+原子rename)。

**Why chosen**:在删除工具语境下,P1/P3/P5 是承重安全原则,宁可牺牲覆盖率也不牺牲安全;张力通过三层 Tier 把"安全 vs 有用"从架构选择变成用户知情选择(informed consent)。

**Consequences**:
- 正面:安全可逆可审计,零重建成本层(Safe)默认回收 ~6-7G,误删可 restore。
- 负面:JetBrains 当前版缓存(12G)需 opt-in 且有重建成本;规则需持续手工补全(Discovery 管道缓解)。
- 残余风险(已声明):flock 为 advisory,不阻止其他工具在检测后打开句柄(窗口压缩至单次 rename syscall);synthetic firmlink 在系统卷间可能共享设备ID(限定用户空间路径,拒绝系统卷)。

**Follow-ups**:实施时补 R5 的 4 条显式测试用例;版本误判 pre-mortem 补一句显式残余声明;后期 monitor 模块。

---

## 4. Pre-mortem(deliberate,3 场景)

### 场景 1:路径穿越导致误删
- **场景**:规则写 `~/Library/Caches/JetBrains/*`,但符号链接 / `..` / firmlink 解析到 `~` 删了用户主目录。
- **缓解(6 步纵深防御)**:
  1. 词法预检:路径含 `..` 段直接拒绝(`path-clean` 词法归一,不碰 FS)
  2. `allowed_roots` 启动时 canonicalize 一次,缓存 canonical 根
  3. `walkdir::WalkDir::new(root).follow_links(false)` + `symlink_metadata`(lstat)拒绝符号链接条目,绝不跟随
  4. 父目录 canonicalize 前缀校验(目标须落在某 allowed_root 的 canonical 形式之下),仅对 basename 操作
  5. `statfs` / `metadata().dev()` 设备 ID 跨卷检测,跨设备/挂载点拒绝
  6. 沙盒容器感知:ccswitch 等按 `bundle_id` 解析 `~/Library/Containers/<bundle-id>/Data/...`
- **残余风险声明**:6 步防御限定于**用户空间路径**(`/Users/`、`~/Library/`、`/tmp/`)。macOS synthetic firmlink 在系统卷与数据卷间可能共享设备 ID,`statfs` 对 synthetic firmlink 可能失效。**本工具不处理系统卷路径**;`allowed_roots` 启动时拒绝任何解析到系统卷(`/System/`、`/usr/`、根卷)的 root。

### 场景 2:删了运行中工具的活跃文件
- **场景**:DataGrip 运行时删其缓存/索引致崩溃;Codex `logs_2.sqlite`(80M,带 WAL)持句柄时删除致空间不释放且不一致。
- **缓解**:
  1. 主检测 = advisory lock:对工具已知锁文件尝试 `flock(LOCK_EX|LOCK_NB)`,`EWOULDBLOCK` → 运行中跳过
  2. 兜底 = `sysinfo` 进程名匹配
  3. **整目录 rename 到 trash**(非递归删内部文件),把非原子窗口压到单次 syscall
  4. SQLite 专项:进程未运行 → 整文件 rename;运行中 → 跳过并报告。**绝不在线 compact / DELETE+VACUUM**
- **残余风险声明**:`flock` 为 **advisory lock**,仅防止 dev-cleaner **自身并发**,不阻止其他工具(JetBrains/Codex)在检测后、rename 前打开目录内文件。残余 TOCTOU 窗口:进程检测通过 → 目标工具启动并打开句柄 → rename 执行。缓解:① 窗口已压缩至单次 rename syscall;② regenerable 层工具 rebuild_cost 已声明,用户知情;③ safe 层目标(旧版目录/日志/telemetry)在工具运行时通常无活跃句柄。

### 场景 3:版本保留误判
- **场景**:把当前版当旧版删(如 2026.2 被规则匹配为旧版)。
- **缓解**:版本真值**多源**,任一源声称该版本为当前则保留:
  1. `/Applications/<Product>.app/Contents/Info.plist` 的 `CFBundleShortVersionString`
  2. `~/Applications/JetBrains Toolbox/<Product>.app/...`(Toolbox 安装)
  3. `~/Library/Application Support/JetBrains/Toolbox/state.json`
  4. config 用户白名单 `keep_versions = ["2025.3"]`
  5. 目录 mtime 早于 `min_age_days`(默认 14)——防"刚卸载想重装"
- **残余风险声明**:非 Toolbox / 非 App Store 安装(手动解压、包管理器)的版本可能不在任何源中;`keep_versions` 白名单作为 catch-all,但依赖用户知识。任一源匹配则保留并报告"未删:版本 X 仍被 <源> 引用"。

---

## 5. 架构与模块

```
dev-cleaner/
├── core/        规则引擎、路径安全(PathGuardian 6步)、Tier 隔离、manifest、报告
├── rules/       每工具一模块(claude/codex/omc/jetbrains/zed/ccswitch/generic)
│                实现 ToolPaths trait + Rule 定义
├── report/      数量/大小/分类 + JSONL manifest
├── monitor/     (后期)磁盘采样/阈值/趋势
├── cli/         scan/clean/restore/purge/report/config/monitor 子命令
└── 安全原语     trash-only 删除,无 rm 路径
```

### 规则模型
```rust
struct Rule {
    id: RuleId,
    tool: &'static str,
    tier: Tier,                          // Safe | Regenerable | Discovery
    allowed_roots: Vec<PathBuf>,         // 启动时 canonicalize
    target: TargetSpec,                 // glob 或 bundle_id 解析
    retention: Retention,               // KeepLatest(N) | OlderThan(Duration) | All
    process_guard: Option<ProcessGuard>,// LockFile(path) | ProcessName(name)
    reversible: bool,                   // 默认 true;false 仅显式 purge 后
    prechecks: Vec<Check>,              // 挂载点/容量/用户确认
    rebuild_cost: Option<Duration>,     // regenerable 层声明重建成本
}
```

**引擎硬约束**:post-canonicalize 的 target 不在其 rule 的 `allowed_roots` 之下 → 拒绝执行该 rule,记入报告。

### 三层 Tier 模型
| Tier | 默认 | 内容 | 重建成本 |
|---|---|---|---|
| **Safe** | 默认开 | 旧版残留、日志、telemetry、过期会话、file-history | 零 |
| **Regenerable** | opt-in | 当前版 JetBrains 缓存、npm、go-build、Cargo registry | 有(rebuild_cost 声明,逐项 confirm) |
| **Discovery** | 只扫描 | 大文件/目录候选报告 | 无(不删) |

### 可逆性(默认不可关闭)
- **唯一删除原语 = 移动到隔离区**(无 rm 路径)
- 同卷:`std::fs::rename`(原子);跨卷:目标卷内 `.devcleaner-quarantine/`
- 每 run 写 manifest:`~/.local/share/dev-cleaner/runs/<run-id>.jsonl`,每行 `{original, canonical, size, sha256?, trash_path, rule_id, tier, timestamp}`
- `restore <run-id>` 反向 rename;`--rule <id>` 过滤
- 隔离区保留期默认 14 天,过期才 `purge`,purge 前再校验 manifest 完整性
- **无 `--no-trash` 标志**;真删只能显式 `purge <run-id>` + 二次确认

### 进程安全
- 主检测 = advisory lock(`fs2::flock`);兜底 = `sysinfo` 进程名
- 整目录原子 rename 到 trash(非递归删)
- SQLite 不在线 compact

### 版本真值多源(见 Pre-mortem 场景 3)

### Discovery → 固化管道(R5)
- `discovery` 子命令:扫描大文件/目录,输出候选报告(JSON+table),每条含建议 Rule 定义(id/tool/tier/target/retention/rebuild_cost)
- `config import-discovery <report.json>`:导入为规则草稿,状态 `draft`
- `config approve-rule <id>`:review 后激活,状态 `active`
- `draft` 状态规则:不参与 clean 执行,只参与 scan 报告(显示为候选);`active` 才参与 clean
- 路径:discovery 扫描 → 报告 → import 为 draft → 用户 review → approve 为 active → 复用。**不自动删**,符合 P2。

---

## 6. 清理规则(基于实测)

### Safe 层(默认)
| 工具 | 规则 |
|---|---|
| JetBrains 旧版 | 扫描 `~/Library/Caches/JetBrains/<Product><Version>`,多源确认非当前,删除整个旧版目录(如 2025.3) |
| JetBrains 日志 | 清空 `~/Library/Logs/JetBrains/*` 内容(保留目录) |
| Codex | 进程未运行时整文件 trash `logs_2.sqlite`;清理 N 天前 sessions、shell_snapshots |
| Claude | 清理 N 天前 projects 会话、telemetry、file-history、paste-cache |
| OMC | 旧版本缓存 `KeepLatest(1)` |
| Zed | hang_traces、旧版 languages/node |
| ccswitch | WebKit/Caches 内容 |
| electron-updater | `*-updater` 目录整体清理(2026-09 实测 ~940M,重下载零成本) |
| macOS 系统更新 | `~/Library/Updates` 内容(已安装即过期) |
| Homebrew portable-ruby | 旧版 `KeepLatest(1)`,等效 `brew cleanup` |

### Regenerable 层(opt-in)
| 目标 | rebuild_cost |
|---|---|
| JetBrains 当前版 Caches | ~15min(重建索引) |
| npm `~/.npm` | 低(重新下载) |
| Yarn `<cache>/Yarn` | 低(重新下载,实测 1.7G) |
| go-build | 低(重新编译) |
| Cargo registry | 低(重新下载) |

### Discovery 层
扫描大文件/目录 → 候选报告 → 固化入规则。

---

## 7. 跨平台策略

**不硬编码 `~/Library/Caches`**。用 `directories::BaseDirs`,每工具实现 `ToolPaths` trait 返回平台特定路径:

| 平台 | cache | data | config |
|---|---|---|---|
| macOS | `~/Library/Caches` | `~/Library/Application Support` | `~/Library/Preferences` |
| Linux | `~/.cache` | `~/.local/share` | `~/.config`(XDG) |
| Windows | `%LOCALAPPDATA%` | `%APPDATA%` | — |

**平台特例**:
- macOS 沙盒容器:按 `bundle_id` 解析 `~/Library/Containers/<bundle-id>/Data/Library/...`
- Windows 大小写不敏感:canonical 路径大小写归一去重(展示保留原大小写)
- Windows 长路径:`dunce` 剥 `\\?\` 前缀

---

## 8. Rust crate 选择

| 领域 | crate | 理由 |
|---|---|---|
| 路径词法归一 | `path-clean` / `normalize-path` | 不碰 FS 去掉 `..` |
| 递归遍历 | `walkdir`(follow_links=false)+ `symlink_metadata` | 删除遍历绝不跟随 symlink |
| Windows UNC | `dunce` | 路径正常化 |
| trash | `trash` | 跨平台,macOS 走 NSWorkspace recycleURLs |
| 文件锁 | `fs2` | flock 检测工具运行 |
| 进程信息 | `sysinfo` | 跨平台进程名(兜底) |
| Info.plist | `plist` | JetBrains 版本检测 |
| CLI | `clap` v4(derive) | 子命令 |
| 序列化 | `serde` + `serde_json` | 报告 + manifest(JSONL) |
| 配置 | `toml` + `serde` | config.toml |
| 跨平台目录 | `directories` | cache/data/config/home |
| 日志 | `tracing` + `tracing-subscriber` + `tracing-appender` | span per rule/target |
| 错误 | `thiserror`(core)+ `anyhow`(cli) | typed + per-rule 可恢复 |
| 测试 | `tempfile` + `assert_fs` + `rstest` | 隔离 fixture、FS 断言、参数化 |
| 终端表格/进度 | `comfy-table`/`tabled` + `indicatif` | 人类可读报告、扫描进度 |

依赖最小化原则:删除工具最小化供应链风险。`rusqlite` 带 C 依赖,v1 不做 SQLite 内省则推迟。

---

## 9. CLI 子命令

| 命令 | 语义 |
|---|---|
| `scan` (`--tier safe\|regenerable\|all`) | 默认 dry-run,输出报告,不写 manifest,不改 FS |
| `clean` (`--tier`,`--yes`) | 默认 trash-to-quarantine;执行前打印摘要+交互确认(`--yes` 跳过);写 manifest |
| `restore <run-id>` (`--rule <id>`) | 反向 rename |
| `purge <run-id>` | **唯一物理删除**,需 `--purge` + 二次确认 |
| `report <run-id>` (`--format json\|table`) | 重放历史报告 |
| `config init\|edit\|show\|import-discovery\|approve-rule` | 配置与规则管理 |
| `monitor` | (后期)守护态采样磁盘,阈值告警 |

**退出码**:0 成功 / 2 部分跳过(进程运行中) / 3 安全拒绝(路径校验/并发锁) / 4 错误

---

## 10. 扩展测试计划(deliberate)

### Unit
- 路径安全 6 步各步独立(词法预检拒绝 `..`、符号链接拒绝、前缀校验、跨卷拒绝、bundle_id 解析、系统卷拒绝)
- 版本多源比较(任一源匹配则保留)
- Tier 隔离(safe 不误删 regenerable)
- 保留策略(KeepLatest / OlderThan)
- manifest 读写、规则 post-canonicalize 落 allowed_roots 校验
- **purge 单元**:只删 manifest 记录且超过 retention_days(14)的条目;purge 后标记 purged(R4)

### Integration
- 真实目录 dry-run 报告生成
- trash 同卷 rename / 跨卷 quarantine
- flock 检测
- restore 反向 rename
- **purge 集成**:14 天前条目 purge 断言物理删除 + manifest purged;3 天前条目不被 purge(R4)
- **并发**:两 dev-cleaner 实例同时 clean 同一 target,第二个因 flock 退出码 3(R6)

### e2e
- 隔离 `tempfile`/`assert_fs` fixtures 建假 JetBrains 多版本树 + 沙盒容器假目录
- 完整 scan → clean → restore 流程,断言只删预期文件
- 幂等:第二次运行报 0 字节
- 进程模拟(持有 flock)则跳过

### Observability
- `tracing` span per rule/target
- 报告 JSON + 人类可读 table
- manifest JSONL
- 退出码语义

### 安全专项
- 符号链接逃逸、`..` 穿越、跨卷(hdiutil 模拟)、空 allowed_roots 拒绝、`reversible=false` 仅 purge 可达、purge 唯一物理删除路径(模块隔离 import + 测试验证无其他 unlink/rmdir 不变量)、并发、manifest 损坏恢复(截断 JSONL 末行,restore 跳过损坏行+告警,完整行正常 restore,报告损坏行数)(R6)

### Discovery 固化管道(R5,Critic minor 建议,实施时补)
- import 创建 draft
- draft 不参与 clean
- approve 转 active
- active 参与 clean

### 版本误判(Critic minor 建议,实施时补)
一句显式残余风险声明:非 Toolbox/非 App Store 安装版本可能不在任何源中,依赖 `keep_versions` 白名单。

---

## 11. 磁盘监控(后期)

- 定期采样磁盘使用(`sysinfo` disks)
- 阈值告警(可配置,如 >85%)
- 历史趋势(SQLite 或 JSONL 存储)
- 可选:磁盘满到阈值时按 Tier 安全序触发清理(Critic 提到的触发式清理策略)

---

## 12. 实施路线图

**Phase 1 — 安全骨架**
- `core/` PathGuardian 6 步 + Rule 引擎 + Tier 隔离
- trash-only + manifest + restore/purge
- flock + 原子 rename
- CLI: scan / clean / restore / purge / report
- 完整测试计划(Unit + Integration + e2e + 安全专项)

**Phase 2 — 规则覆盖**
- Safe 层规则:JetBrains 旧版/日志、Codex、Claude、OMC、Zed、ccswitch
- 清理报告(数量/大小/分类)

**Phase 3 — Regenerable + Discovery**
- Regenerable 层(opt-in,rebuild_cost)
- Discovery 子命令 + 固化管道(import/approve)

**Phase 4 — 额外缓存 + 监控**
- npm / Go / Homebrew / Cargo / pip 规则
- monitor 模块(采样/阈值/趋势)

---

## 13. 共识记录

| 轮次 | Planner | Architect | Critic |
|---|---|---|---|
| 第 1 轮 | 初始计划(规则驱动+canonicalize+psutil) | **ITERATE**:P1/P3/P5 三处阻止合并违反;综合给出6步纵深/trash默认/flock+原子rename/三层Tier | **ITERATE**:R1-R6 修订要求 |
| 第 2 轮 | 整合 R1-R6 修订 | **APPROVE**:P1/P3/P5 闭合,R1-R6 无新问题 | **APPROVE**:R1-R6 闭合,deliberate 强制检查通过(2 处 minor 非阻塞) |

**最终共识:APPROVE**(deliberate 模式)
