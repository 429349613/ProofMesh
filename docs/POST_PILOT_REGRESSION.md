# 二测后统一回归与验收状态（#848）

更新：2026-12-19。本页只记录可复现的自动化结果与仍未完成的外部验收，不把隔离自检或本机合成数据当作公网实测。

## 本次自动化回归（Windows）

环境：Windows、Rust/Cargo 1.97.1、Python 3.12.13；未配置 PostgreSQL 16、Lean/Mathlib 或 Staging 成员凭据。

| 检查 | 结果 |
|---|---|
| `cargo fmt --manifest-path rust/Cargo.toml --all -- --check` | 通过 |
| `cargo clippy --manifest-path rust/Cargo.toml --locked --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --manifest-path rust/Cargo.toml --locked --workspace` | 通过（需 PG16/Lean/真实 Host 的用例按测试自身条件跳过） |
| `python -m pytest -q` | 377 passed，39 skipped（需 PG16/Lean/真实 Host 的用例跳过） |
| `check-rust-layers` 与 `--self-test` | 通过 |

本次修复的跨平台/工具链回归：

- Rust 1.97 的 `clippy::needless_range_loop` 在 `pm-parity-lab` 中的两处告警；保持原有矩阵消元与字典掩码计算语义。
- Windows 构建下 `pm-host` 检查点日志模块中仅 Unix 使用的导入。
- `pm-success-miner` 原子写入测试改为使用真实目录目标触发跨平台失败，不再依赖 Unix 的尾部分隔符行为。
- `pm-worker` 测试在 Windows 上恢复被监听器继承为非阻塞的已接受套接字，并在清空环境变量的探测子进程中保留 `SystemRoot`。

## 仍需外部环境验收

以下项目没有在本次本地运行中完成，不能据此宣称已通过：

| 验收项 | 当前状态 |
|---|---|
| 实际 `closeout-worker` 二进制在最新 Staging 的真实提交、交接、断线恢复与账本对账 | 未验证；需要 Staging 凭据与真实 Worker 网络故障演练 |
| 二测现场真实 S/H 研究产物、模型用量/预算、交付/退修再交/贡献回执与审计导出 | 未验证 |
| 真实 Host 只读监控：>200 分页、账本启用、gzip/429 退避与 10/35/48/55/60 分钟检查点 | 未验证 |
| E3/Vaughan Lean 在 Lean 4.36.0 + Mathlib 上的真实编译/公理回执，以及 E4 合并后环境复跑 | 未验证；本机无 Lean/Mathlib |
| PostgreSQL 16 原生迁移/回滚/恢复与 Host HTTP 容器测试 | 未验证；本机无 PG16；需在 CI 或隔离 PG16 环境执行 |
| Web live-host E2E | 未验证；需要运行中的真实 Host |
