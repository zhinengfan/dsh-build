# 升级 DSH 宿主

在独占、可丢弃的 Git 工作树中升级。构建会更新 Git 跟踪的 `packages/dsh-build-plugin/lib/`。使用独立的 `DSH_HOME` 和不含私人数据的测试 profile。

保留[现有版本和来源](Reference/01-source-ledger.md)。下面的检查针对同一份候选代码。更换代码或宿主后，重新准备并复查受影响的项目。

## 更新版本和锁文件

1. 核对上游 tag 的完整提交和 Node `engines`。检查插件实际调用的接口和[会话索引依赖的 JSONL 布局](architecture.md#会话交接与恢复)。
2. 更新[宿主清单](../scripts/host/package.json)和[插件清单](../packages/dsh-build-plugin/package.json)的 peer、bundle 依赖。更换 Node 时，同步修改 [.nvmrc](../.nvmrc)、插件清单的 `engines.node`，以及 [repo-check 工作流](../.github/workflows/repo-check.yml)和 [npm package CI](../.github/workflows/npm-package-ci.yml) 中的 Node 版本（[repo-check.py](../tools/repo-check.py) 直接读取 `.nvmrc` 并与 `engines.node` 比对，无需修改脚本）。升级 DSH、pnpm 或 Node 时，同步更新[开发指南](development.md)与 [npm package CI](../.github/workflows/npm-package-ci.yml) 中对应的固定版本断言和镜像（含 Node 镜像摘要），再按候选版本执行构建示例，不要删除版本断言。
3. [pnpm-workspace.yaml](../packages/dsh-build-plugin/pnpm-workspace.yaml) 默认仅保留 `autoInstallPeers: false`。仅当新版 bundle 依赖触发 pnpm 发布冷却拦截时，按注册表实际解析结果在 `pnpm-workspace.yaml` 中添加 `minimumReleaseAgeExclude` 精确包名和版本（不加通配符，也不列仅由宿主链接的包）；未触发拦截时不添加，不再需要的旧豁免及时清理。
4. 用选定 Node 随附的 npm 更新宿主的 `package-lock.json`。若更换 npm 或 pnpm，复核宿主清单的 `allowScripts` 和实际插件安装流程。更新插件 `pnpm-lock.yaml`，复核实际解析版本与按需添加的发布冷却豁免（如有）。同步更新来源台账。
5. 按[构建本机模块](development.md#构建本机模块)在插件目录安装锁定依赖并运行 `pnpm link:host`。

## 构建并核对同一份产物

按[构建本机模块](development.md#构建本机模块)和[参与开发](../CONTRIBUTING.md)的检查命令，在同一份候选代码上完成插件类型检查、构建、跨语言测试、本机 release 原生模块构建，以及 Rust `cargo check --locked` 和 `env -u NO_COLOR cargo test --locked --no-fail-fast`。

回到仓库根目录，按 [CI 合包](development.md#ci-合包)和[试装步骤](development.md#安装与卸载)准备与候选版本匹配的包和隔离配置，并检查 Git 跟踪的 `packages/dsh-build-plugin/lib/` 与源码是否同步。

## 核对实际启动

运行 `scripts/host/run dsh --version`。将输出与候选[插件清单](../packages/dsh-build-plugin/package.json)中 `@deepseek-ai/dsh`（及关联 peer）的固定版本对照。不一致时停止。

按目标版本的迁移指南、实际存储后端和 schema 选择检查方法。按[保护和恢复会话数据](#保护和恢复会话数据)的步骤备份，只用试迁移副本启动。

- **CI 自动化门禁项**：[CI 合包](development.md#ci-合包)阶段的 [package-manifest.py](../tools/package-manifest.py)、[repo-check.py](../tools/repo-check.py) 与 [test-installed-package.py](../tools/test-installed-package.py) 自动校验各目标 `.node` 的 SHA-256、Mach-O/ELF 导出符号及 GNU Linux 产物最高 glibc 符号版本不超过 `2.36`；macOS 构建时验签并记录 CDHash，合包时校验记录格式。
- **本地试装手工核对项**：记录实际运行进程使用的 Node、DSH、插件和原生模块路径；按目标核对本地构建、打包产物与实际载入的同一份 `.node` 的 SHA-256（仅 macOS 产物另比对 CDHash），并确认 GNU Linux 运行环境的 glibc 至少为 `2.36`。

## 保护和恢复会话数据

1. 升级前，停止读写同一会话目录的所有进程。把含日志的完整存储目录、附件、设置和 profile 分别复制到备份目录和试迁移目录。确认两份副本和原件相互独立。共享该目录的读写端要一起升级。
2. 如果使用 SQLite，确认两份副本都包含 `.segments/sessions.sqlite`。两份副本还要包含同目录下已有的 `sessions.sqlite-wal`、`sessions.sqlite-shm` 和已有的冷归档目录 `.segments/sessions.sqlite.cold/`。不要用旧版宿主打开已升级的数据库。
3. 把试迁移配置指向试迁移副本。确认副本与原件、备份不共享可写文件或归档路径后再启动。
4. 恢复旧会话后只核对内容，不要续聊、执行命令或试写。即使换了工作目录，旧会话的 `header.cwd` 仍可能指向原项目。此时保存**当前项目**设置会写入原项目的 `.dsh-build/settings.yaml`，工具也可能改动原项目文件。

如果迁移失败、意外出现空库、记录缺失或冷归档正文无法读取，立即停止写入并保留备份。

要回退，把升级前的完整备份复制到新的恢复目录。确认存储、附件和冷归档路径都不指向原件或备份后，用与备份匹配的旧版宿主和插件打开恢复副本。

## 验证 Shell 结果不会串到别的会话

发送消息可能传出内容并产生费用。只在受控测试目录和隔离 profile 中使用获准的测试模型。先核对计费、权限和日志去向。标记只用虚构数据。

1. 打开空会话 A。[核对会话目录](Reference/sessions.md#核对会话目录)后，执行一条带唯一标记的内联 Shell 命令。等结果写入会话，先不要发消息。
2. 在 A 执行 `/new` 创建 B。只运行过 Shell 的 A 仍是草稿，待带入的结果留在 A。确认 ID 已改变，核对 B 的目录，再执行带另一个唯一标记的内联命令。等结果写入，确认两条结果都还没交给模型。
3. 正常退出。重启后用 `/resume` 和 `Ctrl+D` 找到草稿，先恢复 B。核对目录后发一条普通消息。再恢复 A，核对目录后也发一条普通消息。
4. 对照模型实际输入和会话日志。每个会话只能包含自己的标记。同一消息 ID 只结算一次。
5. 再次退出、恢复并发送消息。确认历史仍可查，已领取的结果没有再次投递。另查[输入历史的已知差异](architecture.md#内联-shell-与用户终端)。分别记录输入历史是否重复、模型是否重复收到消息。

分别记录自动检查、真实模型、人工视觉、第三方存储和人工确认。未执行的项目保留为未验证。
