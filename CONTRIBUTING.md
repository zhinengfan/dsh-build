# 参与开发

先按[构建说明](docs/development.md#编译与打包)安装依赖并链接宿主。修复问题时加一个能重现原问题的测试。使用虚构数据，避免提交日志、凭据和本机路径（相关敏感信息与本机路径由 `tools/repo-check.py` 自动拦截）。改动第三方代码时同步更新来源和许可。

| 要检查的规则 | 命令 |
| --- | --- |
| Rust 能按锁文件构建，行为测试通过 | 在 `crates/dsh-build-tui` 运行 `cargo check --locked` 和 `env -u NO_COLOR cargo test --locked --no-fail-fast` |
| 插件类型、生成文件与跨语言测试通过 | 按[构建本机模块](docs/development.md#构建本机模块)准备环境后，在 `packages/dsh-build-plugin` 运行 `../../scripts/host/run pnpm typecheck`、`../../scripts/host/run pnpm build` 和 `../../scripts/host/run pnpm test` |
| 提交文件、许可、来源和代码规则符合要求 | 在干净的仓库根目录运行 `python3 -B tools/repo-check.py` |
| 检查器能拒绝错误样例 | 在仓库根目录运行 `python3 -B tools/test-repo-check.py` |
| 包内容、权限和时间戳正确 | [CI 合包](docs/development.md#ci-合包)时运行 `python3 -B tools/repo-check.py --tgz <包路径> --node-sha256 key=sha256`。按目标重复传入 `--node-sha256`，每个目标恰好一次。`key` 为目标键，`sha256` 为对应构建记录中的 64 位十六进制摘要。 |

运行 `tools/repo-check.py` 和 `tools/test-repo-check.py` 需要 Python `3.11+`。如果 macOS 自带的 `python3` 是 `3.9.6`，会因缺少 `tomllib` 报错。可改用已安装的 Python 3.12 或更新版本，也可通过 `mise` 运行。

```sh
mise exec python@3.12.13 -- python3 -B tools/repo-check.py
mise exec python@3.12.13 -- python3 -B tools/test-repo-check.py
```

检查器读取当前提交，并要求工作树和暂存区干净。过程注释检查没有基线豁免，当前提交必须零命中才能通过。代码规则的单行例外仅适用于 `unsafe-workspace-write` 与 `inherited-environment` 两项代码安全规则，须在本行写明 `repo-check: allow YYYY-MM-DD 具体原因`（日期须严格晚于当天，原因不少于 4 个字符），到期即失效；但目前普通 `20xx` 未来日期注释仍会被过程注释规则中的日期检查拦截，若未来确需启用单行例外，再另行统一两条规则配合。凭据、来源和全文件豁免不能用此方式跳过。检查无法替代对第三方授权和实际终端表现的人工复核。

升级 DSH 宿主版本、锁文件、数据备份与跨会话回归步骤见[宿主升级手册](docs/host-upgrade.md)。
