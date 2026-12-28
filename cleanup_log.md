# 清理记录

日期：2026-12-28

## 已删除项目

| 编号 | 路径 | 大小 | 说明 |
|---|---|---:|---|
| A1 | `E:\AI\FluxHub\windows-shell\target` | 约 49.7 GB | Windows Tauri 壳构建产物 |
| A2 | `E:\AI\FluxHub\target` | 约 18.5 GB | Rust 工作区构建产物（含 debug/release、GNU/MSVC 等历史目录） |
| A3 | `E:\AI\FluxHub\pet-shell\target` | 约 4.7 GB | 桌宠壳构建产物 |
| B1 | `D:\rust\rustup\toolchains\stable-x86_64-pc-windows-gnu` | 约 909 MB | 已弃用的 GNU Rust 工具链；删除前已把 rustup 默认工具链切换为 `stable-x86_64-pc-windows-msvc` |
| C1 | `C:\ProgramData\Microsoft\VisualStudio\Packages` | 清理约 1.24 GB | VS Build Tools 包缓存；保留 `_Channels`、`_Instances` 元数据约 38 MB |
| C3 | `%TEMP%\dd_*` 及 VS 临时残留 | 约 37.3 MB | Visual Studio 安装日志与临时目录 |
| C4 | `D:\tools\cache` | 约 30 MB | Python 安装包与 Build Tools 引导器缓存 |
| C5 | `D:\tools\python-install*.log` | 约 6.8 MB | Python 安装日志 |
| C6 | `D:\tools\hello.pdb`、`D:\tools\backup` | 约 1.3 MB | MSVC 验证调试符号与空目录 |

合计释放约 **75 GB**。

## 清理结果复核

复核日期：2026-12-28

| 编号 | 复核结果 |
|---|---|
| A1 | 路径不存在，已删除 |
| A2 | 路径不存在，已删除 |
| A3 | 路径不存在，已删除 |
| B1 | 路径不存在，已删除；`rustup` 仅剩 `stable-x86_64-pc-windows-msvc` 且为默认工具链 |
| C1 | 已清理，仅剩 `_Channels`、`_Instances` 元数据，共 38.0 MB |
| C3 | `%TEMP%\dd_*` 残留 0 个 |
| C4 | 路径不存在，已删除 |
| C5 | `python-install*.log` 残留 0 个 |
| C6 | `hello.pdb` 与空的 `backup` 目录均不存在，已删除 |

## 磁盘空间变化

按被删内容统计，本次清理释放空间分布：

- **E 盘**：约 72.9 GB（A1 49.7 GB + A2 18.5 GB + A3 4.7 GB）
- **D 盘**：约 0.93 GiB / 0.95 GB（B1 909 MB + C4~C6 合计约 38 MB）
- **C 盘**：约 1.28 GB（C1 包缓存约 1.24 GB + C3 约 37.3 MB）

复核时当前可用空间：

| 盘符 | 可用空间 | 可用字节数 |
|---|---:|---:|
| C: | 60.52 GB | 64,987,832,320 |
| D: | 60.48 GB | 64,936,902,656 |
| E: | 257.74 GB | 276,750,831,616 |