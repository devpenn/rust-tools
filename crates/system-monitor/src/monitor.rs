//! 系统信息采集层: 封装 sysinfo, 输出纯数据快照。

use sysinfo::{Components, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System, Users};

/// 单个 CPU 核心的信息。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct CpuInfo {
    pub name: String,
    pub vendor: String,
    pub usage: f32,
    pub frequency: u64,
}

/// 内存使用情况。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct MemoryInfo {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub percent: f32,
    pub swap_total: u64,
    pub swap_used: u64,
    pub swap_percent: f32,
}

/// 磁盘信息。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub fs_type: String,
    pub total: u64,
    pub available: u64,
    pub percent: f32,
}

/// 网络接口信息。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct NetInfo {
    pub name: String,
    pub mac: Option<String>,
    pub received: u64,
    pub transmitted: u64,
    pub rx_rate: f64,
    pub tx_rate: f64,
}

/// 温度传感器信息。
#[derive(Clone, Debug)]
pub struct TempInfo {
    pub label: String,
    pub temperature: f32,
    pub max: Option<f32>,
    pub critical: Option<f32>,
}

/// 进程信息。
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub user: Option<String>,
    pub cpu_usage: f32,
    pub memory: u64,
    pub status: String,
    pub command: String,
}

/// 系统概览信息。
#[derive(Clone, Debug)]
pub struct SystemOverview {
    pub name: String,
    pub kernel: String,
    pub os_version: String,
    pub host: String,
    pub uptime: u64,
    pub boot_time: String,
}

/// 一次完整的系统快照。
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub overview: SystemOverview,
    pub cpus: Vec<CpuInfo>,
    pub global_cpu_usage: f32,
    pub memory: MemoryInfo,
    pub disks: Vec<DiskInfo>,
    pub networks: Vec<NetInfo>,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub temperatures: Vec<TempInfo>,
    pub top_processes: Vec<ProcessInfo>,
}

/// 系统监控器: 持有 sysinfo 实例, 可多次采样。
pub struct SystemMonitor {
    sys: System,
    disks: Disks,
    networks: Networks,
    components: Components,
    users: Users,
    last_net: Option<std::time::Instant>,
    last_rx: u64,
    last_tx: u64,
}

impl SystemMonitor {
    /// 创建监控器并完成首次采集。
    pub fn new() -> Self {
        let sys = System::new();
        let disks = Disks::new_with_refreshed_list();
        let networks = Networks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();
        let users = Users::new_with_refreshed_list();
        Self {
            sys,
            disks,
            networks,
            components,
            users,
            last_net: None,
            last_rx: 0,
            last_tx: 0,
        }
    }

    /// 采集一次系统快照。
    pub fn snapshot(&mut self, with_procs: bool) -> Snapshot {
        // 刷新 CPU、内存
        self.sys.refresh_cpu_usage();
        // 首次刷新 CPU 用法通常返回 0, 需要短暂等待后再采一次。
        // 这里采用与 sysinfo 示例一致的做法: sleep 后再 refresh。
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();

        let overview = self.collect_overview();
        let (cpus, global_cpu_usage) = self.collect_cpus();
        let memory = self.collect_memory();
        let disks = self.collect_disks();
        let (networks, net_rx_rate, net_tx_rate) = self.collect_networks();
        let temperatures = self.collect_temps();
        let top_processes = if with_procs {
            self.collect_processes()
        } else {
            Vec::new()
        };

        Snapshot {
            overview,
            cpus,
            global_cpu_usage,
            memory,
            disks,
            networks,
            net_rx_rate,
            net_tx_rate,
            temperatures,
            top_processes,
        }
    }

    fn collect_overview(&self) -> SystemOverview {
        let name = System::name().unwrap_or_else(|| "unknown".into());
        let kernel = System::kernel_version().unwrap_or_else(|| "unknown".into());
        let os_version = System::os_version().unwrap_or_else(|| "unknown".into());
        let host = System::host_name().unwrap_or_else(|| "unknown".into());
        let uptime = System::uptime();
        let boot_time = {
            let bt = System::boot_time();
            if bt > 0 {
                format_local_time(bt)
            } else {
                "unknown".to_string()
            }
        };
        SystemOverview {
            name,
            kernel,
            os_version,
            host,
            uptime,
            boot_time,
        }
    }

    fn collect_cpus(&self) -> (Vec<CpuInfo>, f32) {
        let cpus: Vec<CpuInfo> = self
            .sys
            .cpus()
            .iter()
            .map(|c| CpuInfo {
                name: c.name().to_string(),
                vendor: c.vendor_id().to_string(),
                usage: c.cpu_usage(),
                frequency: c.frequency(),
            })
            .collect();
        let global = self.sys.global_cpu_usage();
        (cpus, global)
    }

    fn collect_memory(&self) -> MemoryInfo {
        let total = self.sys.total_memory();
        let used = self.sys.used_memory();
        let available = total.saturating_sub(used);
        let percent = if total > 0 {
            (used as f64 / total as f64 * 100.0) as f32
        } else {
            0.0
        };
        let swap_total = self.sys.total_swap();
        let swap_used = self.sys.used_swap();
        let swap_percent = if swap_total > 0 {
            (swap_used as f64 / swap_total as f64 * 100.0) as f32
        } else {
            0.0
        };
        MemoryInfo {
            total,
            used,
            available,
            percent,
            swap_total,
            swap_used,
            swap_percent,
        }
    }

    fn collect_disks(&mut self) -> Vec<DiskInfo> {
        self.disks.refresh();
        self.disks
            .iter()
            .map(|d| {
                let total = d.total_space();
                let available = d.available_space();
                let used = total.saturating_sub(available);
                let percent = if total > 0 {
                    (used as f64 / total as f64 * 100.0) as f32
                } else {
                    0.0
                };
                DiskInfo {
                    name: d.name().to_string_lossy().to_string(),
                    mount_point: d.mount_point().to_string_lossy().to_string(),
                    fs_type: format!("{:?}", d.file_system()),
                    total,
                    available,
                    percent,
                }
            })
            .collect()
    }

    fn collect_networks(&mut self) -> (Vec<NetInfo>, f64, f64) {
        self.networks.refresh();
        let now = std::time::Instant::now();
        let mut total_rx: u64 = 0;
        let mut total_tx: u64 = 0;
        let out: Vec<NetInfo> = self
            .networks
            .iter()
            .map(|(name, data)| {
                total_rx = total_rx.saturating_add(data.total_received());
                total_tx = total_tx.saturating_add(data.total_transmitted());
                let mac = data.mac_address();
                NetInfo {
                    name: name.to_string(),
                    mac: if mac.is_unspecified() {
                        None
                    } else {
                        Some(mac.to_string())
                    },
                    received: data.total_received(),
                    transmitted: data.total_transmitted(),
                    rx_rate: 0.0,
                    tx_rate: 0.0,
                }
            })
            .collect();

        // 计算整体上下行速率。
        let mut rx_rate = 0.0;
        let mut tx_rate = 0.0;
        if let Some(prev) = self.last_net {
            let elapsed = now.duration_since(prev).as_secs_f64();
            if elapsed > 0.0 {
                rx_rate = (total_rx.saturating_sub(self.last_rx)) as f64 / elapsed;
                tx_rate = (total_tx.saturating_sub(self.last_tx)) as f64 / elapsed;
            }
        }
        self.last_net = Some(now);
        self.last_rx = total_rx;
        self.last_tx = total_tx;
        (out, rx_rate, tx_rate)
    }

    fn collect_temps(&mut self) -> Vec<TempInfo> {
        self.components.refresh();
        self.components
            .iter()
            .map(|c| TempInfo {
                label: c.label().to_string(),
                temperature: c.temperature(),
                max: if c.max() > 0.0 { Some(c.max()) } else { None },
                critical: c.critical(),
            })
            // 过滤掉无效的负温读数 (某些传感器在不可读时返回负值)
            .filter(|t| t.temperature >= 0.0)
            .collect()
    }

    fn collect_processes(&mut self) -> Vec<ProcessInfo> {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::everything(),
        );
        let mut procs: Vec<ProcessInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, p)| {
                let user = p.user_id().and_then(|uid| {
                    self.users
                        .iter()
                        .find(|u| u.id() == uid)
                        .map(|u| u.name().to_string())
                });
                ProcessInfo {
                    pid: pid.as_u32(),
                    name: p.name().to_string_lossy().to_string(),
                    user,
                    cpu_usage: p.cpu_usage(),
                    memory: p.memory(),
                    status: format!("{:?}", p.status()),
                    command: p
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy().to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                }
            })
            .collect();
        // 按 CPU 占用降序, 取前 10
        procs.sort_by(|a, b| {
            b.cpu_usage
                .partial_cmp(&a.cpu_usage)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        procs.truncate(10);
        procs
    }
}

impl Default for SystemMonitor {
    fn default() -> Self {
        Self::new()
    }
}

/// 将 Unix 时间戳格式化为可读的 UTC 时间字符串 (避免额外依赖)。
fn format_local_time(secs: u64) -> String {
    // 基于 Civil from days 算法 (Howard Hinnant), 将秒数转为 UTC 日期时间。
    let days = (secs / 86400) as i64;
    let rem = (secs % 86400) as i64;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // 1970-01-01 是该算法的起点, z = days + 719468
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        year, m, d, hour, minute, second
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_formats() {
        assert_eq!(format_local_time(0), "1970-01-01 00:00:00 UTC");
    }

    #[test]
    fn known_timestamp() {
        // 2024-01-01 00:00:00 UTC = 1704067200
        assert_eq!(format_local_time(1_704_067_200), "2024-01-01 00:00:00 UTC");
    }
}
