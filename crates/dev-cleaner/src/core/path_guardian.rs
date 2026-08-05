//! 路径安全核心:6 步纵深路径防御(PLAN.md §4 场景 1 / §5)。
//!
//! 对每个待删目标按序校验,任一步失败即拒绝该目标(返回错误,记入报告)。
//! 错误不会导致 panic,调用方据 `GuardError` 决定如何记录与跳过。
//!
//! # 6 步防御
//!
//! 1. **词法预检**:路径含 `..` 段直接拒绝(不碰文件系统)
//! 2. **allowed_roots 启动时 canonicalize**:缓存 canonical 根 + 设备 ID;拒绝系统卷
//! 3. **walkdir 不跟随符号链接**:`follow_links(false)` + `symlink_metadata`(lstat)
//! 4. **父目录 canonicalize 前缀校验**:目标父目录须落在某 allowed_root 之下
//! 5. **设备 ID 跨卷检测**:比较目标与 allowed_root 的设备 ID
//! 6. **bundle_id 容器解析**:沙盒应用按 `~/Library/Containers/<bundle-id>/Data/...` 解析
//!
//! # 残余假设(显式声明)
//!
//! - macOS synthetic firmlink 在系统卷与数据卷间可能共享设备 ID,`statfs` 对
//!   synthetic firmlink 可能失效。**本工具不处理系统卷路径**;`allowed_roots`
//!   启动时拒绝任何解析到系统卷(`/System/`、`/usr/`、`/`、`/bin/`、`/sbin/`、
//!   `/etc/`)的 root。
//! - 6 步防御**限定用户空间路径**(`/Users/`、`~/Library/`、`/tmp/`)。
//! - `flock` 为 advisory lock,不阻止其他工具在检测后打开句柄(窗口压缩至单次
//!   rename syscall,见 PLAN §4 场景 2)。
//! - 步 4 的父目录 canonicalize 会解析父路径中的符号链接;canonicalize 后仍须
//!   落在 allowed_root 之下,否则拒绝。这是必要的(确认位置),且步 3 已保证
//!   target 本身不是符号链接。

use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use thiserror::Error;

// ─────────────────────────── GuardError ───────────────────────────

/// 路径安全校验错误。任一防御步骤失败时返回对应变体。
///
/// 所有变体携带足够信息用于审计报告;`Serialize` 便于写入 JSONL manifest。
#[derive(Debug, Clone, Error, Serialize, PartialEq)]
pub enum GuardError {
    /// 步 1:路径含 `..` 段,词法穿越。
    #[error("lexical traversal detected (.. segment): {path}")]
    LexicalTraversal { path: String },

    /// 步 3:检测到符号链接,拒绝跟随。
    #[error("symlink detected, refusing to follow: {path}")]
    SymlinkDetected { path: String },

    /// 步 4:目标不在任何 allowed_root 之下。
    #[error("target outside allowed roots: {path}")]
    OutsideAllowedRoots { path: String },

    /// 步 5:目标与 allowed_root 在不同设备 / 挂载点上。
    #[error("cross-device: {target} (dev {target_dev}) vs root {root} (dev {root_dev})")]
    CrossDevice {
        target: String,
        target_dev: u64,
        root: String,
        root_dev: u64,
    },

    /// 步 2:allowed_root 解析到系统卷。
    #[error("allowed root resolves to system volume: {path}")]
    SystemVolumeRoot { path: String },

    /// canonicalize 失败(路径不存在或无权限)。
    #[error("canonicalization failed for {path}: {detail}")]
    CanonicalizationFailed { path: String, detail: String },

    /// 元数据获取失败(lstat / stat)。
    #[error("metadata failed for {path}: {detail}")]
    MetadataFailed { path: String, detail: String },

    /// allowed_roots 为空。
    #[error("no allowed roots provided")]
    EmptyAllowedRoots,

    /// 无法获取 home 目录(bundle_id 容器解析需要)。
    #[error("home directory not found")]
    HomeDirNotFound,

    /// walkdir 遍历失败。
    #[error("walk failed: {0}")]
    WalkFailed(String),
}

// ─────────────────────────── DeviceProbe ───────────────────────────

/// 设备 ID 探测 trait。
///
/// 抽象 `stat().dev()` 获取,便于测试注入 mock 模拟跨卷场景
/// (PLAN §10 安全专项:跨卷检测 mock)。
pub trait DeviceProbe: Send + Sync {
    /// 获取路径所在设备 ID。
    ///
    /// 实现应使用 `symlink_metadata`(lstat)而非 `metadata`(stat),
    /// 避免对符号链接目标取设备 ID(步 3 已保证 target 非 symlink,
    /// 但 lstat 更防御性)。
    fn device_id(&self, path: &Path) -> Result<u64, GuardError>;
}

/// 生产环境设备 ID 探测:用 `symlink_metadata`(lstat)。
pub struct SystemDeviceProbe;

impl DeviceProbe for SystemDeviceProbe {
    fn device_id(&self, path: &Path) -> Result<u64, GuardError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            return std::fs::symlink_metadata(path)
                .map(|m| m.dev())
                .map_err(|e| GuardError::MetadataFailed {
                    path: path.display().to_string(),
                    detail: e.to_string(),
                });
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Err(GuardError::MetadataFailed {
                path: path.display().to_string(),
                detail: "device ID probe not supported on non-Unix".to_string(),
            })
        }
    }
}

// ─────────────────────────── CanonicalRoot ───────────────────────────

/// 启动时 canonicalize 并缓存设备 ID 的 allowed_root(步 2 产物)。
#[derive(Debug, Clone)]
struct CanonicalRoot {
    path: PathBuf,
    device_id: u64,
}

// ─────────────────────────── PathGuardian ───────────────────────────

/// 路径安全守卫:对每个待删目标执行 6 步纵深防御校验。
///
/// 构造时 canonicalize 所有 allowed_roots 并缓存(步 2);运行时对每个
/// target 按序执行词法预检 -> symlink 检测 -> 父目录前缀校验 -> 设备 ID
/// 跨卷检测。任一步失败即拒绝,不继续后续步骤。
///
/// # 线程安全
///
/// `PathGuardian` 内部状态在构造后不可变(`roots` + `device_probe`),
/// 可安全共享。`device_probe` 为 `Box<dyn DeviceProbe + Send + Sync>`。
///
/// `Debug` 手动实现(跳过 `device_probe`,因为 `dyn DeviceProbe` 不实现 `Debug`)。
pub struct PathGuardian {
    /// 步 2 缓存:canonicalize + 系统卷过滤后的根(含设备 ID)。
    roots: Vec<CanonicalRoot>,
    /// 步 5 设备 ID 探测(可注入 mock)。
    device_probe: Box<dyn DeviceProbe>,
}

impl std::fmt::Debug for PathGuardian {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PathGuardian")
            .field("roots", &self.roots)
            .field("device_probe", &"<dyn DeviceProbe>")
            .finish()
    }
}

impl PathGuardian {
    // ── 构造(步 2)──

    /// 创建 PathGuardian,用系统默认设备探测(`SystemDeviceProbe`)。
    ///
    /// 步 2:对每个 allowed_root 执行 `canonicalize`,缓存 canonical 路径与
    /// 设备 ID。拒绝:
    /// - 空 `allowed_roots`
    /// - canonicalize 失败的 root
    /// - 解析到系统卷的 root
    pub fn new(allowed_roots: Vec<PathBuf>) -> Result<Self, GuardError> {
        Self::with_device_probe(allowed_roots, Box::new(SystemDeviceProbe))
    }

    /// 创建 PathGuardian,注入自定义设备探测(测试用)。
    pub fn with_device_probe(
        allowed_roots: Vec<PathBuf>,
        probe: Box<dyn DeviceProbe>,
    ) -> Result<Self, GuardError> {
        if allowed_roots.is_empty() {
            return Err(GuardError::EmptyAllowedRoots);
        }

        let mut roots = Vec::with_capacity(allowed_roots.len());
        for root in allowed_roots {
            // 步 2a: canonicalize(解析符号链接,确定真实物理路径)
            let canonical = root.canonicalize().map_err(|e| {
                GuardError::CanonicalizationFailed {
                    path: root.display().to_string(),
                    detail: e.to_string(),
                }
            })?;

            // 步 2b: 拒绝系统卷
            if is_system_volume(&canonical) {
                return Err(GuardError::SystemVolumeRoot {
                    path: canonical.display().to_string(),
                });
            }

            // 步 2c: 缓存设备 ID(步 5 预取,避免运行时重复 stat)
            let device_id = probe.device_id(&canonical)?;

            roots.push(CanonicalRoot {
                path: canonical,
                device_id,
            });
        }

        Ok(Self {
            roots,
            device_probe: probe,
        })
    }

    // ── 步 1 / 3 / 4 / 5: 单 target 校验 ──

    /// 校验单个待删目标。
    ///
    /// 按序执行步 1(词法预检)-> 步 3(symlink 检测)-> 步 4(父目录前缀
    /// 校验)-> 步 5(设备 ID 跨卷检测)。任一步失败立即返回错误。
    ///
    /// **不跟随符号链接**:步 3 用 `symlink_metadata`(lstat)确认 target
    /// 本身不是符号链接;步 4 的 `parent.canonicalize()` 会解析父路径中的
    /// 符号链接,但 canonicalize 后仍须落在 allowed_root 之下。
    pub fn validate_target(&self, target: &Path) -> Result<(), GuardError> {
        // ── 步 1: 词法预检 ──
        // 路径含 `..` 段直接拒绝(不碰 FS)。
        // `path-clean` 的 `clean` 可做词法归一化,但显式检查
        // `Component::ParentDir` 是最直接的穿越检测。
        if target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(GuardError::LexicalTraversal {
                path: target.display().to_string(),
            });
        }

        // ── 步 3: symlink 检测(lstat,不跟随)──
        let lmeta = std::fs::symlink_metadata(target).map_err(|e| {
            GuardError::MetadataFailed {
                path: target.display().to_string(),
                detail: e.to_string(),
            }
        })?;
        if lmeta.file_type().is_symlink() {
            return Err(GuardError::SymlinkDetected {
                path: target.display().to_string(),
            });
        }

        // ── 步 4: 父目录 canonicalize 前缀校验 ──
        // PLAN: "父目录 canonicalize 后须落在某 allowed_root 之下;
        //        仅对 basename 操作"
        let matched_root = self.validate_prefix(target)?;

        // ── 步 5: 设备 ID 跨卷检测 ──
        // 比较 target 与 matched_root 的设备 ID。
        // 用注入的 device_probe(便于测试 mock)。
        let target_dev = self.device_probe.device_id(target)?;
        if target_dev != matched_root.device_id {
            return Err(GuardError::CrossDevice {
                target: target.display().to_string(),
                target_dev,
                root: matched_root.path.display().to_string(),
                root_dev: matched_root.device_id,
            });
        }

        Ok(())
    }

    /// 步 4 实现:父目录 canonicalize + 前缀校验。
    ///
    /// 先用 PLAN 指定方式(canonicalize parent,仅 basename 不碰);若 parent
    /// 不在任何 root 下,回退到 canonicalize target 本身(覆盖 target 恰好是
    /// allowed_root 自身的场景)。步 3 已确认 target 非 symlink,回退安全。
    fn validate_prefix(&self, target: &Path) -> Result<&CanonicalRoot, GuardError> {
        // 尝试 1: parent canonicalize(PLAN 指定方式)
        if let Some(parent) = target.parent() {
            let canonical_parent = parent.canonicalize().map_err(|e| {
                GuardError::CanonicalizationFailed {
                    path: parent.display().to_string(),
                    detail: e.to_string(),
                }
            })?;
            if let Some(root) = self.find_containing_root(&canonical_parent) {
                return Ok(root);
            }
        }

        // 尝试 2: target 本身 canonicalize
        // (覆盖 target == allowed_root 的场景;步 3 已确认非 symlink)
        let canonical_target = std::fs::canonicalize(target).map_err(|e| {
            GuardError::CanonicalizationFailed {
                path: target.display().to_string(),
                detail: e.to_string(),
            }
        })?;
        self.find_containing_root(&canonical_target).ok_or_else(|| {
            GuardError::OutsideAllowedRoots {
                path: target.display().to_string(),
            }
        })
    }

    // ── 步 6: bundle_id 容器解析 ──

    /// 解析沙盒应用容器路径(步 6)。
    ///
    /// 按 `~/Library/Containers/<bundle-id>/Data/<relative>` 构造路径。
    /// 用 `directories::BaseDirs` 获取 home(跨平台)。
    ///
    /// **仅解析路径,不校验**。调用方应在实际删除前调用 `validate_target`
    /// 走步 1-5 校验,或直接用 `validate_container_target` 一步到位。
    pub fn resolve_container_path(
        bundle_id: &str,
        relative: &Path,
    ) -> Result<PathBuf, GuardError> {
        let base_dirs = directories::BaseDirs::new().ok_or(GuardError::HomeDirNotFound)?;
        let home = base_dirs.home_dir();
        let container = home
            .join("Library/Containers")
            .join(bundle_id)
            .join("Data");
        Ok(container.join(relative))
    }

    /// 步 6 + 步 1-5:解析容器路径并校验。
    ///
    /// 便捷方法:先 `resolve_container_path` 构造路径,再 `validate_target`
    /// 校验。返回校验通过的容器路径。
    pub fn validate_container_target(
        &self,
        bundle_id: &str,
        relative: &Path,
    ) -> Result<PathBuf, GuardError> {
        let target = Self::resolve_container_path(bundle_id, relative)?;
        self.validate_target(&target)?;
        Ok(target)
    }

    // ── 步 3 完整版: 安全遍历 ──

    /// 安全遍历:walkdir `follow_links(false)` + 每个条目 lstat 检查。
    ///
    /// 遍历 `root` 下所有条目,遇到符号链接立即返回 `SymlinkDetected`。
    /// `root` 须在 allowed_roots 之下(先 canonicalize + 前缀校验)。
    ///
    /// 返回所有非符号链接条目的路径(含 root 自身)。
    pub fn safe_walk(&self, root: &Path) -> Result<Vec<PathBuf>, GuardError> {
        // canonicalize root 并校验在 allowed_roots 之下
        let canonical = root.canonicalize().map_err(|e| {
            GuardError::CanonicalizationFailed {
                path: root.display().to_string(),
                detail: e.to_string(),
            }
        })?;
        self.find_containing_root(&canonical)
            .ok_or_else(|| GuardError::OutsideAllowedRoots {
                path: canonical.display().to_string(),
            })?;

        let mut entries = Vec::new();
        for entry in walkdir::WalkDir::new(&canonical).follow_links(false) {
            let entry = entry.map_err(|e| GuardError::WalkFailed(e.to_string()))?;

            // 步 3: lstat 检查,符号链接条目直接拒绝,绝不跟随
            // follow_links(false) 时 entry.file_type() 等价于 lstat 结果
            if entry.file_type().is_symlink() {
                return Err(GuardError::SymlinkDetected {
                    path: entry.path().display().to_string(),
                });
            }
            entries.push(entry.path().to_path_buf());
        }
        Ok(entries)
    }

    // ── 内部辅助 ──

    /// 查找包含给定 canonical 路径的 allowed_root(组件级前缀匹配)。
    ///
    /// `Path::starts_with` 是组件级匹配,非字符串前缀:
    /// `/a/b` starts_with `/a` -> true;`/a/bc` starts_with `/a` -> false。
    fn find_containing_root(&self, path: &Path) -> Option<&CanonicalRoot> {
        self.roots
            .iter()
            .find(|root| path.starts_with(&root.path))
    }

    /// 返回已缓存的 canonical roots(调试 / 报告用)。
    pub fn canonical_roots(&self) -> Vec<&Path> {
        self.roots.iter().map(|r| r.path.as_path()).collect()
    }
}

// ─────────────────────────── is_system_volume ───────────────────────────

/// 判断 canonicalize 后的路径是否落在系统卷上(步 2b)。
///
/// macOS canonicalize 后的系统卷前缀:
/// - `/`(根卷本身)
/// - `/System/...`
/// - `/usr/...`
/// - `/bin/...`、`/sbin/...`(macOS 上是真实目录,非符号链接)
/// - `/private/etc/...`(`/etc` -> `/private/etc` 符号链接)
///
/// 允许的用户空间:
/// - `/Users/...`
/// - `/private/tmp/...`(`/tmp` -> `/private/tmp`)
/// - `/private/var/folders/...`(macOS `$TMPDIR` 在此,用户空间)
fn is_system_volume(path: &Path) -> bool {
    // 根卷本身
    if path == Path::new("/") {
        return true;
    }

    let mut comps = path.components();

    // 第一个组件应为 RootDir(绝对路径)
    if comps.next() != Some(Component::RootDir) {
        return false;
    }

    // 第一个实际路径段
    match comps.next() {
        Some(Component::Normal(first)) => match first.to_str() {
            // macOS 上 /bin, /sbin 是真实目录(非符号链接),需显式拒绝
            Some("System") | Some("usr") | Some("bin") | Some("sbin") => true,
            Some("private") => {
                // /private/etc 是系统卷(/etc -> /private/etc)
                // /private/var 和 /private/tmp 是用户空间(macOS $TMPDIR 在 /private/var/folders)
                match comps.next() {
                    Some(Component::Normal(second)) => matches!(second.to_str(), Some("etc")),
                    _ => false,
                }
            }
            _ => false,
        },
        // 只有 RootDir,等价于根卷
        None => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_system_volume_basic() {
        assert!(is_system_volume(Path::new("/")));
        assert!(is_system_volume(Path::new("/System")));
        assert!(is_system_volume(Path::new("/System/Library")));
        assert!(is_system_volume(Path::new("/usr")));
        assert!(is_system_volume(Path::new("/usr/bin")));
        assert!(is_system_volume(Path::new("/bin")));
        assert!(is_system_volume(Path::new("/sbin")));
        assert!(is_system_volume(Path::new("/private/etc")));

        // 用户空间(允许)
        assert!(!is_system_volume(Path::new("/Users")));
        assert!(!is_system_volume(Path::new("/Users/foo/Library")));
        assert!(!is_system_volume(Path::new("/private/tmp")));
        assert!(!is_system_volume(Path::new("/private/tmp/abc")));
        // macOS $TMPDIR 在 /private/var/folders 下,是用户空间
        assert!(!is_system_volume(Path::new("/private/var/folders/T/.tmp123")));
    }
}
