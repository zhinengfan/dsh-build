# 参与开发

先按[构建说明](README.md#编译与打包)安装依赖并链接宿主。改动尽量集中，修复问题时加一个能重现原问题的测试。请用虚构数据，避免提交日志、凭据和本机路径。改动第三方代码时同步更新来源和许可。

| 要检查的规则 | 命令 |
| --- | --- |
| Rust 能按锁文件构建，行为测试通过 | 在 `crates/dsh-build-tui` 运行 `cargo check --locked` 和 `env -u NO_COLOR cargo test --locked --no-fail-fast` |
| 插件源码与生成文件一致，跨语言测试通过 | 在 `packages/dsh-build-plugin` 运行 `../../scripts/host/run pnpm build` 和 `../../scripts/host/run pnpm test` |
| 提交文件、许可、来源和代码规则符合要求 | 在干净的仓库根目录运行 `python3 -B tools/repo-check.py` |
| 检查器能拒绝错误样例 | 在仓库根目录运行 `python3 -B tools/test-repo-check.py` |
| 包内容、权限和时间戳正确 | 构建后运行 `python3 -B tools/repo-check.py --tgz .artifacts/release/dsh-build-plugin-0.0.1.tgz`，有独立的原生文件摘要时加 `--node-sha256 <摘要>` |

检查器读取当前提交，并要求工作树和暂存区干净。过程注释检查没有基线豁免，当前提交必须零命中才能通过。`--strict` 仅为兼容旧命令而保留，不改变检查结果。代码规则的单行例外须在本行写明 `repo-check: allow 2027-01-01 具体原因`，日期到期即失效。凭据、来源和全文件豁免不能用此方式跳过。检查无法替代对第三方授权和实际终端表现的人工复核。
