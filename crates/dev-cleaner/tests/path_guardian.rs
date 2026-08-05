//! path_guardian 安全专项测试(PLAN.md §10)。
//!
//! 覆盖:
//! - 符号链接逃逸(步 3)
//! - `..` 穿越(步 1)
//! - 跨卷(步 5,mock DeviceProbe)
//! - 系统卷拒绝(步 2)
//! - 合法路径通过
//! - 空 allowed_roots 拒绝
//! - safe_walk 符号链接拒绝(步 3 完整版)
//! - bundle_id 容器解析(步 6)
//! - 前缀校验:精确组件匹配(步 4)

use std::path::{Path, PathBuf};

use assert_fs::TempDir;
use dev_cleaner::core::path_guardian::{DeviceProbe, GuardError, PathGuardian};

// ──────────────────────── mock DeviceProbe ────────────────────────

/// 可注入的设备探测 mock。
///
/// 精确匹配:路径 == override.path 时返回 override.dev;
/// 否则返回 default。
struct MockDeviceProbe {
    overrides: Vec<(PathBuf, u64)>,
    default: u64,
}

impl MockDeviceProbe {
    fn new(default: u64) -> Self {
        Self {
            overrides: Vec::new(),
            default,
        }
    }

    fn with_override(mut self, path: PathBuf, dev: u64) -> Self {
        self.overrides.push((path, dev));
        self
    }
}

impl DeviceProbe for MockDeviceProbe {
    fn device_id(&self, path: &Path) -> Result<u64, GuardError> {
        for (p, dev) in &self.overrides {
            if p.as_path() == path {
                return Ok(*dev);
            }
        }
        Ok(self.default)
    }
}

// ──────────────────────── 步 1: 词法预检 ────────────────────────

#[test]
fn lexical_traversal_rejects_dotdot() {
    let tmp = TempDir::new().unwrap();
    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();

    // 路径含 .. 段
    let target = tmp.path().join("../../../etc/passwd");
    let err = guardian.validate_target(&target).unwrap_err();
    assert!(
        matches!(err, GuardError::LexicalTraversal { .. }),
        "expected LexicalTraversal, got {err:?}"
    );
}

#[test]
fn lexical_traversal_rejects_embedded_dotdot() {
    let tmp = TempDir::new().unwrap();
    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();

    // 嵌入式 ../
    let target = tmp.path().join("sub/../../etc/passwd");
    let err = guardian.validate_target(&target).unwrap_err();
    assert!(
        matches!(err, GuardError::LexicalTraversal { .. }),
        "expected LexicalTraversal, got {err:?}"
    );
}

#[test]
fn lexical_traversal_rejects_absolute_dotdot() {
    let tmp = TempDir::new().unwrap();
    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();

    // 绝对路径含 ..
    let target = PathBuf::from("/etc/../passwd");
    let err = guardian.validate_target(&target).unwrap_err();
    assert!(matches!(err, GuardError::LexicalTraversal { .. }));
}

// ──────────────────────── 步 2: 系统卷拒绝 ────────────────────────

#[test]
fn system_volume_rejected_in_new() {
    // /System 和 /usr 在 macOS 上 canonicalize 后仍为自身
    for path in ["/System", "/usr", "/System/Library"] {
        let err = PathGuardian::new(vec![PathBuf::from(path)]).unwrap_err();
        assert!(
            matches!(err, GuardError::SystemVolumeRoot { .. }),
            "path {path}: expected SystemVolumeRoot, got {err:?}"
        );
    }
}

#[test]
fn system_volume_symlink_resolved_rejected() {
    // /bin, /sbin, /etc 在 macOS 上是符号链接,canonicalize 后:
    //   /bin -> /usr/bin, /sbin -> /usr/sbin, /etc -> /private/etc
    // 均应被 is_system_volume 拒绝
    for path in ["/bin", "/sbin", "/etc"] {
        let err = PathGuardian::new(vec![PathBuf::from(path)]).unwrap_err();
        assert!(
            matches!(err, GuardError::SystemVolumeRoot { .. }),
            "path {path}: expected SystemVolumeRoot, got {err:?}"
        );
    }
}

#[test]
fn root_volume_rejected() {
    let err = PathGuardian::new(vec![PathBuf::from("/")]).unwrap_err();
    assert!(
        matches!(err, GuardError::SystemVolumeRoot { .. }),
        "expected SystemVolumeRoot for /, got {err:?}"
    );
}

// ──────────────────────── 步 3: 符号链接拒绝 ────────────────────────

#[test]
fn symlink_target_rejected() {
    let tmp = TempDir::new().unwrap();
    // 在 allowed_root 内创建 symlink -> /etc/passwd
    let link = tmp.path().join("evil_link");
    std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    let err = guardian.validate_target(&link).unwrap_err();
    assert!(
        matches!(err, GuardError::SymlinkDetected { .. }),
        "expected SymlinkDetected, got {err:?}"
    );
}

#[test]
fn symlink_to_allowed_root_rejected() {
    // 即使 symlink 指向 allowed_root 内的合法文件,也拒绝(symlink 本身不跟随)
    let tmp = TempDir::new().unwrap();
    let real_file = tmp.path().join("real.txt");
    std::fs::write(&real_file, "data").unwrap();
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real_file, &link).unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    let err = guardian.validate_target(&link).unwrap_err();
    assert!(
        matches!(err, GuardError::SymlinkDetected { .. }),
        "expected SymlinkDetected, got {err:?}"
    );
}

#[test]
fn symlink_in_walk_rejected() {
    let tmp = TempDir::new().unwrap();
    // 在 allowed_root 子目录内创建 symlink
    let subdir = tmp.path().join("subdir");
    std::fs::create_dir(&subdir).unwrap();
    let link = subdir.join("link");
    std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    let err = guardian.safe_walk(tmp.path()).unwrap_err();
    assert!(
        matches!(err, GuardError::SymlinkDetected { .. }),
        "expected SymlinkDetected in walk, got {err:?}"
    );
}

// ──────────────────────── 步 4: 前缀校验 ────────────────────────

#[test]
fn outside_allowed_roots_rejected() {
    let tmp1 = TempDir::new().unwrap();
    let tmp2 = TempDir::new().unwrap();
    let file = tmp2.path().join("file.txt");
    std::fs::write(&file, "data").unwrap();

    let guardian = PathGuardian::new(vec![tmp1.path().to_path_buf()]).unwrap();
    let err = guardian.validate_target(&file).unwrap_err();
    assert!(
        matches!(err, GuardError::OutsideAllowedRoots { .. }),
        "expected OutsideAllowedRoots, got {err:?}"
    );
}

#[test]
fn prefix_match_is_component_level() {
    let tmp = TempDir::new().unwrap();
    // allowed_root = tmp/safe
    let safe_dir = tmp.path().join("safe");
    std::fs::create_dir(&safe_dir).unwrap();
    // 兄弟目录 safeevil(名字前缀相似但不是 safe 组件)
    let evil_dir = tmp.path().join("safeevil");
    std::fs::create_dir(&evil_dir).unwrap();
    let evil_file = evil_dir.join("file.txt");
    std::fs::write(&evil_file, "data").unwrap();

    let guardian = PathGuardian::new(vec![safe_dir]).unwrap();
    let err = guardian.validate_target(&evil_file).unwrap_err();
    assert!(
        matches!(err, GuardError::OutsideAllowedRoots { .. }),
        "expected OutsideAllowedRoots (component-level prefix), got {err:?}"
    );
}

#[test]
fn target_is_allowed_root_itself_accepted() {
    // target 恰好是 allowed_root 自身
    let tmp = TempDir::new().unwrap();
    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    guardian.validate_target(tmp.path()).unwrap();
}

// ──────────────────────── 步 5: 跨卷检测 ────────────────────────

#[test]
fn cross_device_rejected() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, "data").unwrap();

    // mock: root -> dev 1,target(file) -> dev 2(跨设备)
    let probe = MockDeviceProbe::new(1).with_override(file.clone(), 2);

    let guardian =
        PathGuardian::with_device_probe(vec![tmp.path().to_path_buf()], Box::new(probe)).unwrap();

    let err = guardian.validate_target(&file).unwrap_err();
    assert!(
        matches!(err, GuardError::CrossDevice { .. }),
        "expected CrossDevice, got {err:?}"
    );
}

#[test]
fn cross_device_error_carries_dev_ids() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, "data").unwrap();

    let probe = MockDeviceProbe::new(10).with_override(file.clone(), 20);

    let guardian =
        PathGuardian::with_device_probe(vec![tmp.path().to_path_buf()], Box::new(probe)).unwrap();

    match guardian.validate_target(&file).unwrap_err() {
        GuardError::CrossDevice {
            target_dev,
            root_dev,
            ..
        } => {
            assert_eq!(target_dev, 20);
            assert_eq!(root_dev, 10);
        }
        other => panic!("expected CrossDevice, got {other:?}"),
    }
}

#[test]
fn same_device_accepted() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("file.txt");
    std::fs::write(&file, "data").unwrap();

    // 所有路径同一设备(42)
    let probe = MockDeviceProbe::new(42);
    let guardian =
        PathGuardian::with_device_probe(vec![tmp.path().to_path_buf()], Box::new(probe)).unwrap();

    guardian.validate_target(&file).unwrap();
}

// ──────────────────────── 空 allowed_roots ────────────────────────

#[test]
fn empty_allowed_roots_rejected() {
    let err = PathGuardian::new(vec![]).unwrap_err();
    assert!(matches!(err, GuardError::EmptyAllowedRoots));
}

// ──────────────────────── 合法路径 ────────────────────────

#[test]
fn valid_file_accepted() {
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("cache.txt");
    std::fs::write(&file, "data").unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    guardian.validate_target(&file).unwrap();
}

#[test]
fn valid_nested_file_accepted() {
    let tmp = TempDir::new().unwrap();
    let subdir = tmp.path().join("a/b/c");
    std::fs::create_dir_all(&subdir).unwrap();
    let file = subdir.join("deep.txt");
    std::fs::write(&file, "data").unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    guardian.validate_target(&file).unwrap();
}

#[test]
fn valid_directory_accepted() {
    let tmp = TempDir::new().unwrap();
    let subdir = tmp.path().join("subdir");
    std::fs::create_dir(&subdir).unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    guardian.validate_target(&subdir).unwrap();
}

#[test]
fn multiple_allowed_roots_accepted() {
    let tmp1 = TempDir::new().unwrap();
    let tmp2 = TempDir::new().unwrap();

    let file1 = tmp1.path().join("a.txt");
    let file2 = tmp2.path().join("b.txt");
    std::fs::write(&file1, "a").unwrap();
    std::fs::write(&file2, "b").unwrap();

    let guardian =
        PathGuardian::new(vec![tmp1.path().to_path_buf(), tmp2.path().to_path_buf()]).unwrap();

    guardian.validate_target(&file1).unwrap();
    guardian.validate_target(&file2).unwrap();
}

// ──────────────────────── 步 6: bundle_id 容器解析 ────────────────────────

#[test]
fn container_path_resolves_under_home() {
    let path =
        PathGuardian::resolve_container_path("com.ccswitch.desktop", Path::new("Library/Caches"))
            .unwrap();
    assert!(path.ends_with(
        "Library/Containers/com.ccswitch.desktop/Data/Library/Caches"
    ));
}

#[test]
fn container_path_uses_home_from_base_dirs() {
    let path =
        PathGuardian::resolve_container_path("com.example.app", Path::new("Documents")).unwrap();
    // 应在 home 目录下(用 HOME 环境变量验证,不直接依赖 directories crate)
    let home = std::env::var("HOME").unwrap();
    let home = PathBuf::from(home);
    assert!(path.starts_with(&home));
    assert!(path.ends_with("Library/Containers/com.example.app/Data/Documents"));
}

// ──────────────────────── safe_walk ────────────────────────

#[test]
fn safe_walk_lists_files_no_symlinks() {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("a.txt"), "a").unwrap();
    std::fs::create_dir(tmp.path().join("sub")).unwrap();
    std::fs::write(tmp.path().join("sub/b.txt"), "b").unwrap();

    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    let entries = guardian.safe_walk(tmp.path()).unwrap();

    // 应包含:root 自身、a.txt、sub、sub/b.txt(至少 4 个)
    assert!(entries.len() >= 4, "expected >= 4 entries, got {}", entries.len());

    // 确认包含预期文件
    let entry_strs: Vec<String> = entries
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    assert!(entry_strs
        .iter()
        .any(|s| s.ends_with("a.txt")));
    assert!(entry_strs
        .iter()
        .any(|s| s.ends_with("b.txt")));
}

#[test]
fn safe_walk_rejects_outside_root() {
    let tmp1 = TempDir::new().unwrap();
    let tmp2 = TempDir::new().unwrap();

    let guardian = PathGuardian::new(vec![tmp1.path().to_path_buf()]).unwrap();
    let err = guardian.safe_walk(tmp2.path()).unwrap_err();
    assert!(
        matches!(err, GuardError::OutsideAllowedRoots { .. }),
        "expected OutsideAllowedRoots, got {err:?}"
    );
}

// ──────────────────────── canonical_roots 访问 ────────────────────────

#[test]
fn canonical_roots_returns_cached() {
    let tmp = TempDir::new().unwrap();
    let guardian = PathGuardian::new(vec![tmp.path().to_path_buf()]).unwrap();
    let roots = guardian.canonical_roots();
    assert_eq!(roots.len(), 1);
    // 返回的应是 canonicalize 后的路径
    let expected = tmp.path().canonicalize().unwrap();
    assert_eq!(roots[0], expected);
}
