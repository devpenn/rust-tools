# system-info-demo

一个用 Rust 编写的 **原生 GUI** 系统监控工具，基于 [`sysinfo`](https://crates.io/crates/sysinfo) 采集数据、[`eframe`](https://crates.io/crates/eframe) (egui) 渲染界面。

## 功能

- **系统概览** - 主机名、操作系统、内核版本、运行时长、启动时间
- **CPU** - 总体使用率进度条 + 实时折线图 + 每核心使用率
- **内存** - RAM / Swap 进度条 + 实时折线图
- **磁盘** - 挂载点、文件系统类型、容量与使用率
- **网络** - 上下行速率实时折线图 + 接口列表 (MAC / 累计流量)
- **温度** - 传感器读数及最大/临界阈值, 超限高亮
- **进程** - Top 10 进程列表, 点击列标题可排序 (CPU / 内存 / PID / 名称)

## 运行

```sh
# 方式一: 打包成 .app (推荐, 双击不会弹终端)
./build_app.sh
# 然后双击 target/release/system-info-demo.app
# 或用命令打开:
open target/release/system-info-demo.app

# 方式二: 直接运行二进制 (会先弹出终端窗口)
cargo run --release

# 方式三: 直接运行编译好的可执行文件
./target/release/system-info-demo
```

打开后会弹出一个原生窗口, 自动每 2 秒刷新数据, 关闭窗口即退出。

## 构建

```sh
cargo build --release
```

产物为 `target/release/system-info-demo`, 是一个独立的原生可执行文件 (macOS 上为 Mach-O arm64)。

## 项目结构

```
src/
├── main.rs    # GUI 入口 (eframe App)、后台采集线程、各区块渲染
├── monitor.rs # 数据采集层: 封装 sysinfo, 输出 Snapshot
└── format.rs  # 格式化工具: 字节、时长、速率
```

### 架构

数据采集在 **后台线程** 中运行, 通过 `mpsc::channel` 将快照发送到 UI 线程, 避免阻塞界面渲染。历史数据 (CPU / 内存 / 网络曲线) 保留最近 120 个采样点。

## 测试

```sh
cargo test
```

## 已知限制

- macOS 上 `sysinfo` 无法读取 CPU 频率, CPU 型号显示为数字代号。
- 网络速率需在第二次采样后才有数值 (首次无基准)。
- 部分系统进程因权限不足而无法读取内存/用户信息。
