# 参与开发

先按[构建说明](docs/development.md#编译与打包)安装依赖并链接宿主。改动尽量集中，修复问题时加一个能重现原问题的测试。用虚构数据，避免提交日志、凭据和本机路径。改动第三方代码时同步更新来源和许可。

| 要检查的规则 | 命令 |
| --- | --- |
| Rust 能按锁文件构建，行为测试通过 | 在 `crates/dsh-build-tui` 运行 `cargo check --locked` 和 `env -u NO_COLOR cargo test --locked --no-fail-fast` |
| 插件源码与生成文件一致，跨语言测试通过 | 在 `packages/dsh-build-plugin` 运行 `../../scripts/host/run pnpm build` 和 `../../scripts/host/run pnpm test` |
| 提交文件、许可、来源和代码规则符合要求 | 在干净的仓库根目录运行 `python3 -B tools/repo-check.py` |
| 检查器能拒绝错误样例 | 在仓库根目录运行 `python3 -B tools/test-repo-check.py` |
| 包内容、权限和时间戳正确 | [CI 合包](docs/development.md#ci-合包)时运行 `python3 -B tools/repo-check.py --tgz <包路径> --node-sha256 key=sha256`。按目标重复传入 `--node-sha256`，每个目标恰好一次。`key` 为目标键，`sha256` 为对应构建记录中的 64 位十六进制摘要。 |

运行 `tools/repo-check.py` 和 `tools/test-repo-check.py` 需要 Python `3.11+`。如果 macOS 自带的 `python3` 是 `3.9.6`，会因缺少 `tomllib` 报错。可改用已安装的 Python 3.12 或更新版本，也可通过 `mise` 运行。

```sh
mise exec python@3.12.13 -- python3 -B tools/repo-check.py
mise exec python@3.12.13 -- python3 -B tools/test-repo-check.py
```

检查器读取当前提交，并要求工作树和暂存区干净。过程注释检查没有基线豁免，当前提交必须零命中才能通过。`--strict` 仅为兼容旧命令而保留，不改变检查结果。代码规则的单行例外须在本行写明 `repo-check: allow 2027-01-01 具体原因`，日期到期即失效。凭据、来源和全文件豁免不能用此方式跳过。检查无法替代对第三方授权和实际终端表现的人工复核。

## 升级 DSH 宿主

以下是升级步骤，不代表候选版本已通过检查。

在独占、可丢弃的 Git 工作树中升级。构建会更新 Git 跟踪的 `packages/dsh-build-plugin/lib/`。使用独立的 `DSH_HOME` 和不含私人数据的测试 profile。

保留[现有版本和来源](docs/Reference/01-source-ledger.md)。下面的检查针对同一份候选代码。更换代码或宿主后，重新准备并复查受影响的项目。

### 更新版本和锁文件

1. 核对上游 tag 的完整提交和 Node `engines`。检查插件实际调用的接口和[会话索引依赖的 JSONL 布局](docs/architecture.md#会话交接与恢复)。
2. 更新[宿主清单](scripts/host/package.json)和[插件清单](packages/dsh-build-plugin/package.json)的 peer、bundle 依赖。更换 Node 时，同步修改 [.nvmrc](.nvmrc) 和插件的 `engines.node`。
3. 先按新版 bundle 实际从注册表解析的依赖重算 [pnpm-workspace.yaml](packages/dsh-build-plugin/pnpm-workspace.yaml) 的 `minimumReleaseAgeExclude`。只列需豁免的精确包名和版本。去掉旧版本，不加通配符或仅由宿主链接的包。
4. 用选定 Node 随附的 npm 更新宿主的 `package-lock.json`。若更换 npm 或 pnpm，复核宿主清单的 `allowScripts` 和实际插件安装流程。更新插件 `pnpm-lock.yaml`，复核实际解析版本和豁免清单。同步更新来源台账。
5. 在插件目录运行 `../../scripts/host/run pnpm install --frozen-lockfile` 和 `../../scripts/host/run pnpm link:host`。

### 构建并核对同一份产物

在 `packages/dsh-build-plugin` 运行以下命令。

```sh
../../scripts/host/run pnpm typecheck
../../scripts/host/run pnpm build
../../scripts/host/run pnpm test
../../scripts/host/run scripts/build-native.sh release
```

在 `crates/dsh-build-tui` 运行以下命令。

```sh
env -u NO_COLOR cargo test --locked
```

回到仓库根目录。按[打包步骤](docs/development.md#编译与打包)和[试装步骤](docs/development.md#安装与卸载)准备与候选版本匹配的包和隔离配置。检查 Git 跟踪的 `packages/dsh-build-plugin/lib/` 与源码是否同步。

### 核对实际启动

运行 `scripts/host/run dsh --version`。将输出与候选[插件清单](packages/dsh-build-plugin/package.json)中 `@deepseek-ai/dsh-session` 的固定版本对照。不一致时停止。

按目标版本的迁移指南、实际存储后端和 schema 选择检查方法。按[保护和恢复会话数据](#保护和恢复会话数据)的步骤备份，只用试迁移副本启动。

记录进程实际使用的 Node、DSH、插件和原生模块路径。按目标核对构建、打包和实际载入的同一份 `.node` 的 SHA-256。仅 macOS 产物另比对 CDHash。GNU Linux 产物所需的最高 glibc 符号版本不能超过 `2.36`，运行环境的 glibc 至少为 `2.36`。

### 保护和恢复会话数据

1. 升级前，停止读写同一会话目录的所有进程。把含日志的完整存储目录、附件、设置和 profile 分别复制到备份目录和试迁移目录。确认两份副本和原件相互独立。共享该目录的读写端要一起升级。
2. 如果使用 SQLite，确认两份副本都包含 `.segments/sessions.sqlite`。两份副本还要包含同目录下已有的 `sessions.sqlite-wal`、`sessions.sqlite-shm` 和已有的冷归档目录 `.segments/sessions.sqlite.cold/`。不要用旧版宿主打开已升级的数据库。
3. 把试迁移配置指向试迁移副本。确认副本与原件、备份不共享可写文件或归档路径后再启动。
4. 恢复旧会话后只核对内容，不要续聊、执行命令或试写。即使换了工作目录，旧会话的 `header.cwd` 仍可能指向原项目。此时保存**当前项目**设置会写入原项目的 `.dsh-build/settings.yaml`，工具也可能改动原项目文件。

如果迁移失败、意外出现空库、记录缺失或冷归档正文无法读取，立即停止写入并保留备份。

要回退，把升级前的完整备份复制到新的恢复目录。确认存储、附件和冷归档路径都不指向原件或备份后，用与备份匹配的旧版宿主和插件打开恢复副本。

### 验证 Shell 结果不会串到别的会话

发送消息可能传出内容并产生费用。只在受控测试目录和隔离 profile 中使用获准的测试模型。先核对计费、权限和日志去向。标记只用虚构数据。

1. 打开空会话 A。[核对会话目录](docs/Reference/sessions.md#核对会话目录)后，执行一条带唯一标记的内联 Shell 命令。等结果写入会话，先不要发消息。
2. 在 A 执行 `/new` 创建 B。只运行过 Shell 的 A 仍是草稿，待带入的结果留在 A。确认 ID 已改变，核对 B 的目录，再执行带另一个唯一标记的内联命令。等结果写入，确认两条结果都还没交给模型。
3. 正常退出。重启后用 `/resume` 和 `Ctrl+D` 找到草稿，先恢复 B。核对目录后发一条普通消息。再恢复 A，核对目录后也发一条普通消息。
4. 对照模型实际输入和会话日志。每个会话只能包含自己的标记。同一消息 ID 只结算一次。
5. 再次退出、恢复并发送消息。确认历史仍可查，已领取的结果没有再次投递。另查[输入历史的已知差异](docs/architecture.md#内联-shell-与用户终端)。分别记录输入历史是否重复、模型是否重复收到消息。

分别记录自动检查、真实模型、人工视觉、第三方存储和人工确认。未执行的项目保留为未验证。
