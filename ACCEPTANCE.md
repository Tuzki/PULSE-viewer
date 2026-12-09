# PULSE Viewer v1.0 验收报告

验收日期 2026-12-09（Asia/Shanghai）。数据来自 `PULSE-case-set`。三份指定 PEVT 与任务最初提供的求解器输出逐字节一致。

## Phase 1 · Rust 核心与对拍

`scripts/golden.py` 直接导入求解器的 `tools/sample_pevt.py`，使用 SciPy 1.17.1 生成参考。测试使用精确 T128 格点，包含事件前后 1 tick、演化段中点、任意采样时刻和稳态展开周期边界。

| 样例 | 采样时刻 | 模拟通道 | 对 SciPy 最大绝对误差 | 原门槛 < 1e-10 |
| --- | ---: | ---: | ---: | --- |
| rohm-c006-d-buck | 1,501 | 7 | 2.132e-14 | 通过 |
| rohm-c019-dot-phase-shift-full-bridge | 1,142 | 9 | 8.772e-6 | 未通过 |

Buck 的 Section 10 中，701 条 BOOL 和 700 条 EVENT 的时刻、版本、微步与值全部一致。

对全桥超过原阈值的 **626 个时刻**，以 66 位十进制独立执行 Taylor 矩阵指数与平方，Rust Padé(13) 与该参考的所有通道最大绝对差为 **5.684e-14**。SciPy 偏差峰值出现在 CH005，T128 为 `["0","936874788830251730","12896322938942510495"]`，Rust 为 `300.0141885856733 V`，SciPy 为 `300.0141973574251 V`。严格对拍脚本仍返回非零退出码，保留验收门槛。Rust 对刚性分支使用双倍双精度中间运算。

### 性能基准

macOS ARM64，release 构建，视窗宽 1,200 px。视窗计时包括 Rust 计算与小端二进制帧编码，属于进程内测试。大文件 86,243,186 字节，含 341,649 事件、37 模态、13 维状态。CSV 包含三片约 32 MiB 文件和 539 字节终点片，共 300,001 行。

| 操作 | 实测 |
| --- | ---: |
| PEVT 打开、校验和建立索引 | 666.37 ms |
| PEVT 全览 0–0.3 s，全部 14 个模拟通道 | 中位数 7.25 ms，最大 7.87 ms |
| PEVT 深缩放 0.200100–0.200125 s，全部 14 个模拟通道 | 中位数 0.23 ms，最大 0.45 ms |
| CSV 四片解析、拼接和索引 | 387.08 ms |
| CSV 全览，全部 18 个通道 | 中位数 5.55 ms，最大 6.30 ms |
| CH003 同 Pane 两源查询 + 全窗差值 | 24.13 ms，300,001 原始差值 |
| CH003 两源查询 + 深缩放差值 | 中位数 0.093 ms，最大 0.11 ms |

CH003 全览差值 RMS 为 `1.3925e-14 V`，最大绝对值为 `1.0445e-12 V`。

~~~sh
cargo build --release --manifest-path src-tauri/Cargo.toml -p pulse-wave-core
python3 scripts/golden.py --audit-stiff --solver /path/to/pulse-solver-v2.5 --cases /path/to/PULSE-case-set
src-tauri/target/release/replay bench /path/to/PULSE-case-set/rohm-a021-d-vienna-pfc/pulse_v2.5/out.pevt /path/to/PULSE-case-set/rohm-a021-d-vienna-pfc/plecs/waveforms_001.csv
~~~

## Phase 2 · IPC 与交互

- `npm run build` 通过 TypeScript 检查与 Vite 生产构建。
- macOS 窗口实际绘制两个 uPlot Pane，含两源叠加和独立差值波形。A/B 行显示两源电压约 −311.13 V / +311.13 V，差值卡片显示 RMS、最大绝对值和原始点数。
- X 框选缩到 96.2150886–190.220538 ms，两 Pane 时间轴一致，差值统计更新为 94,005 原始点。单独 Y 框选保留同一 X 视窗。
- Buck 的 VOUT、OFF EVENT 与 GATE BOOL 可同时显示。时间轴与状态栏标注 6.9824–300 ms 稳态展开范围，放大至 6.78049873–9.05239918 ms 后可在展开区定位 A 游标。

## Phase 3 · 桌面与打包

- `cargo test --workspace` 的 5 项核心测试全部通过。默认 `npm run tauri build` 成功生成 ARM64 `pulse-viewer.app`，通过 `codesign --verify --strict`，最终包已启动并复验 Buck 波形。托管环境的 `hdiutil` 无法创建设备镜像，因此默认 macOS 构建产物采用独立 `.app`。

- 使用真实样例的临时副本完成 `PEVT → 追加 waveforms_001.csv → 四片自动合并 → CH003 同 Pane → 新建 A − B Pane`。CLI 多文件启动也完成两源注册，按参数顺序显示 DS-1 PEVT 与 DS-2 CSV。最终包从 Case Set 原始路径直接追加首片后，同样合并为 300,001 行。
- 在 Buck 会话启用自动重载。对临时副本执行原子替换后，窗口显示「已重载 · 版本 1」，6.29683243–110.520266 ms 视窗与三条已选通道保持原值。
- macOS ARM64 为本次实测平台。Windows x64 和 Linux x64 提供打包配置，尚待对应平台实测。
