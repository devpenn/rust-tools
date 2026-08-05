//! 数值与时间格式化工具。

/// 将字节数格式化为人类可读形式 (KiB/MiB/GiB...)。
pub fn bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", bytes, UNITS[0])
    } else {
        format!("{:.2} {}", size, UNITS[unit_idx])
    }
}

/// 每秒字节数 (速率) 格式化, 使用 SI 后缀。
pub fn rate(bytes_per_sec: u64) -> String {
    const UNITS: &[&str] = &["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    if bytes_per_sec == 0 {
        return "0 B/s".to_string();
    }
    let mut size = bytes_per_sec as f64;
    let mut unit_idx = 0;
    while size >= 1000.0 && unit_idx < UNITS.len() - 1 {
        size /= 1000.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{} {}", bytes_per_sec, UNITS[0])
    } else {
        format!("{:.2} {}", size, UNITS[unit_idx])
    }
}

/// 将秒数格式化为 `Xd Xh Xm Xs` 形式 (省略前导零分段)。
pub fn duration(secs: u64) -> String {
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    let parts: Vec<String> = [(days, "d"), (hours, "h"), (minutes, "m"), (seconds, "s")]
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, u)| format!("{v}{u}"))
        .collect();
    if parts.is_empty() {
        "0s".to_string()
    } else {
        parts.join(" ")
    }
}

/// 渲染一个 ASCII 进度条, 长度可定制。
#[allow(dead_code)]
pub fn bar(percent: f32, width: usize) -> String {
    let pct = percent.clamp(0.0, 100.0);
    let filled = ((pct / 100.0) * width as f32).round() as usize;
    let filled = filled.min(width);
    let empty = width - filled;
    format!("[{}{}]", "#".repeat(filled), "-".repeat(empty))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_zero() {
        assert_eq!(bytes(0), "0 B");
    }

    #[test]
    fn bytes_kib() {
        assert_eq!(bytes(1024), "1.00 KiB");
    }

    #[test]
    fn bytes_mib() {
        assert_eq!(bytes(1024 * 1024), "1.00 MiB");
    }

    #[test]
    fn duration_zero() {
        assert_eq!(duration(0), "0s");
    }

    #[test]
    fn duration_complex() {
        assert_eq!(duration(86400 + 3600 + 60 + 1), "1d 1h 1m 1s");
    }

    #[test]
    fn bar_full() {
        assert_eq!(bar(100.0, 10), "[##########]");
    }

    #[test]
    fn bar_half() {
        assert_eq!(bar(50.0, 10), "[#####-----]");
    }
}
