# PULSE Viewer v1.0

PULSE 工具链的本地桌面波形查看器。支持将 `.pevt` 事件流和 PLECS CSV 加载到同一会话，在多个 Pane 中叠加、测量和比较。

## 使用

- **打开文件**替换会话。**追加导入**保留现有数据集。也可以拖入文件后选择导入方式。
- 选中 `waveforms_001.csv` 会自动拼接同目录的连续分片。信号树保留原列名，并显示可用的 `provenance.json` 元件名称和单位。
- 在信号树勾选通道并分配 Pane。通过「同名通道对照」把匹配通道放在同一 Pane。用每个数据集的 `Δt` 调整对齐，正值向右平移。
- 用 X、Y、XY 工具框选缩放。滚轮以指针位置缩放时间轴，Shift + 滚轮缩放 Y 轴。平移工具或鼠标右键拖动联动平移。按 F、双击图表或点击「适应全部」恢复全时域与自动 Y 轴。
- 点击画布移动选中的 A/B 游标，也可直接拖动 A/B 线。在测量面板输入秒值并按 Enter 可精确定位。PEVT 按事件流求值，CSV 游标在原始采样点之间使用线性插值。
- 创建 A − B 差值通道时可选择新建 Pane 或使用现有 Pane。PEVT 与 CSV 对照按 CSV 原始时刻求值，并对当前共同视窗内全部有效原始差值计算 RMS 和最大绝对值。
- 在数据集上启用「自动重载」后可监听写入和原子替换。成功重载保留 Pane、启用的通道和缩放范围。加载失败会显示诊断并保留已显示的文件版本。

~~~sh
pulse-viewer model.pevt waveforms_001.csv
~~~

macOS 从命令行启动时，可使用 `pulse-viewer.app/Contents/MacOS/pulse-viewer`。同一次启动中的 CSV 分片会按数据集归组。

## 构建

需要 Node.js 22.12+、Rust 1.89+ 和对应平台的 [Tauri 开发依赖](https://v2.tauri.app/start/prerequisites/)。

~~~sh
npm ci
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --workspace
npm run tauri build
~~~

| 构建平台 | 产物与用户级运行方式 |
| --- | --- |
| macOS ARM64 | `src-tauri/target/release/bundle/macos/pulse-viewer.app`，使用 ad-hoc 签名，可从用户可写目录启动 |
| Windows x64 | NSIS 当前用户安装包，使用 WebView2 |
| Linux x64 | AppImage。没有 FUSE 的系统可用 `--appimage-extract-and-run` |

平台配置分别位于 `src-tauri/tauri.{macos,windows,linux}.conf.json`。本次平台实测见 [验收报告](ACCEPTANCE.md)。

## 实现

`pulse-wave-core` 独立完成 PULSEES1 校验、T128 事件定位、稳态取模、Padé(13) 重建、CSV 装载与包络、差值和误差统计。Tauri 持有数据集注册表，用后台线程解析与查询，通过 `tauri::ipc::Response` 返回 little-endian `f64` 帧。React 与 Zustand 管理视图状态，uPlot faceted 模式直接读取各通道各自的 `Float64Array` 时间轴和值。

~~~mermaid
flowchart LR
  Input["文件对话框 / 拖放 / CLI"] --> Registry["Rust DatasetRegistry"]
  Watch["目录事件监听"] --> Registry
  Registry --> Replay["PEVT · T128 / expm / 折叠"]
  Registry --> CSV["PLECS · 列式存储 / 极值索引"]
  Replay --> Compare["CSV 原始时刻差值"]
  CSV --> Compare
  Replay --> Binary["Tauri 二进制 IPC"]
  CSV --> Binary
  Compare --> Binary
  Binary --> Viewer["uPlot Pane / 数字泳道 / 双游标"]
  Viewer --> Registry
~~~

PEVT 细视窗插入开关事件左右极限。全览按像素聚合已索引的事件左右值与段内采样极值。CSV 包络保留每桶原始 min/max 及其时序。

## 许可证

PULSE Viewer 按 GNU 通用公共许可证第 3 版或任何后续版本发布（`GPL-3.0-or-later`）。[许可证全文](LICENSE)
