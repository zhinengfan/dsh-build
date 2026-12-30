# 上游来源与运行基线

## 本机 host 绑定与运行基线

| 组件 | 工作树使用的版本 | 版本依据 |
|---|---|---|
| Node.js | `24.22.3` | [.nvmrc](../../.nvmrc) 和[插件清单](../../packages/dsh-build-plugin/package.json) |
| DeepSeek Harness | `@deepseek-ai/dsh@0.4.0-rc.2` | [宿主清单](../../scripts/host/package.json)和 [npm 锁文件](../../scripts/host/package-lock.json) |
| pnpm | `12.21.0` | 与 DSH 共用 npm 锁文件 |
| 本地文件引用 | `@deepseek-ai/dsh-file-reference-local@0.4.0-rc.2` | [宿主锁文件](../../scripts/host/package-lock.json)和 [bundle 配置](../../packages/dsh-build-plugin/cordis.patch.yml) |
| 原生模块 | `dsh_build_tui.<key>.node` | [插件清单](../../packages/dsh-build-plugin/package.json)的 `files` 字段决定随包分发的目标 |

[宿主入口](../../scripts/host/run)用 mise 定位指定的 Node。首次使用或工具缺失、版本输入改变时，它用 Node 随附的 npm 在 `scripts/host/` 运行 `npm ci`。npm 12 由宿主清单的 `allowScripts` 精确放行 `pnpm@12.21.0` 的安装脚本，生成供 DSH 安装插件时直接执行的 pnpm。后续启动和构建复用同一工作树的安装。`scripts/host/run dsh --version` 显示该安装的版本。

插件声明了 49 个可选 peer，包括与宿主同版的 47 个 DSH 包、`@deepseek-ai/cordis@4.3.0` 和 `@deepseek-ai/schemastery@3.21.0`。[插件锁文件](../../packages/dsh-build-plugin/pnpm-lock.yaml)单独锁定 `yaml` 和开发依赖。`pnpm link:host` 通过[宿主解析器](../../scripts/lib/host-install.mjs)定位 DSH。[链接脚本](../../packages/dsh-build-plugin/scripts/link-host-packages.mjs)逐项核对 peer 的精确版本。即使版本相同，Node 载入两份模块也可能让插件和宿主使用不同的服务实例。

下列命令的工作目录为 `packages/dsh-build-plugin/`。

| 链接脚本的调用方式 | 作用范围 |
|---|---|
| `pnpm link:host` | 只更新开发目录 `packages/dsh-build-plugin/node_modules/` 下的链接。 |
| `node scripts/link-host-packages.mjs --profile <插件目录>` | 更新指定插件目录中的链接。目标必须是开发目录本身或本工作树 `.artifacts/` 下的目录。 |
| `node scripts/link-host-packages.mjs --check-profile <插件目录>` | 只检查同样的目标。链接不匹配时返回错误。 |

两个带参数的模式都要求目标 `package.json` 与开发目录的清单文本一致。若目标的 `node_modules` 或其下的 `@deepseek-ai` 是符号链接，脚本拒绝操作。

本地文件引用和 `@deepseek-ai/dsh-workspace` 均由宿主提供，bundle 只负责装配。宿主兼容检查核对 CLI 与 DSH peer，链接脚本另核对 Cordis、Schemastery 和实际目录。DeepSeek 登录使用 `@deepseek-ai/dsh-host-webserver` 接收本机回环回调。

## 原生目标

[目标表](../../tools/native_targets.py)记录 Rust 构建目标、二进制格式和版本下限。macOS 列出模块的部署目标，Linux 列出运行时所需的 glibc 版本。

| 目标键 | Rust 构建目标 | 格式 | 版本下限 |
|---|---|---|---|
| `darwin-arm64` | `aarch64-apple-darwin` | Mach-O | macOS 11.0 |
| `darwin-x64` | `x86_64-apple-darwin` | Mach-O | macOS 13.5 |
| `linux-arm64-gnu` | `aarch64-unknown-linux-gnu` | ELF64 LE | glibc 2.36 |
| `linux-x64-gnu` | `x86_64-unknown-linux-gnu` | ELF64 LE | glibc 2.36 |

## 固定的上游源码

| 项目 | 版本和完整提交 | 用途 |
|---|---|---|
| [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/tree/29eacede0b60be1d4943f53ab40854d55a207ffd) | `dsh-v0.4.0-rc.2` 对应 `29eacede0b60be1d4943f53ab40854d55a207ffd` | 核对 Cordis、会话、工具、模型、权限与配置。 |
| [Grok Build](https://github.com/xai-org/grok-build/tree/eb267feff13129e568df38fb6fdf0ceb65f735d6) | `eb267feff13129e568df38fb6fdf0ceb65f735d6` | 富输入、Markdown 源码和终端交互参考。 |

当前固定在 `dsh-v0.4.0-rc.2`。源码比对以表中提交为准。实际启动使用锁定的 npm 包。Cargo 直接编译仓内的 Grok 源码。

本仓 npm 锁实际解析到 `@earendil-works/pi-ai@1.12.0`。上游[源码锁](https://github.com/deepseek-ai/deepseek-harness/blob/29eacede0b60be1d4943f53ab40854d55a207ffd/pnpm-lock.yaml)使用带补丁的 `1.11.0`。[上游补丁目录](https://github.com/deepseek-ai/deepseek-harness/tree/29eacede0b60be1d4943f53ab40854d55a207ffd/patches)中的 pi-ai 补丁在 OpenAI 兼容接口中读取并回放 Gemini 工具调用的 `extra_content.google.thought_signature`。本仓安装的 `1.12.0` 的 `dist/api/openai-completions.js` 中未见相同的字段读写。真实提供方的回放行为尚未验证。

共享会话目录的旧 V4 读取器可能拒绝带继承投递记录的普通分支。数据兼容性见[上游普通分支说明](https://github.com/deepseek-ai/deepseek-harness/blob/29eacede0b60be1d4943f53ab40854d55a207ffd/docs/upgrade-guide/v0.2.1-rc.3/independent-session-forks/guide.zh.md)和[迁移前的数据保护](../../CONTRIBUTING.md#保护和恢复会话数据)。

## 历史来源与许可边界

2026-12-25 通过 GitHub API 只读核对了 `xai-org/grok-build` 的两次提交。

- `2bdd1d6a6369de0e8c68132ea4539e9abd9e14a8`（2026-09-29，`Source-Revision: 559751fdcec02d413e4c57c8832ab275e4f44980`）。[固定标题计算](../../crates/dsh-build-tui/src/fullscreen/sticky.rs)改编了该版本的算法。[折叠估算](../../crates/dsh-build-tui/src/fullscreen.rs)中的 `user_prompt_is_foldable` 改编自 `scrollback/blocks/user.rs` 的 `is_foldable`。[粘贴路径识别](../../crates/dsh-build-tui/src/tui/paste_path.rs)移植自 `xai-grok-pager-render/src/prompt_images.rs`，按 DSH 附件限制调整，无法附加图片时保留路径文本。
- `d71f6e0c1f5acc5469e503e192fe14824e6f8c90`（2026-08-17，`Source-Revision: c2dab005c2b53c99209dc6faf82153d782f76ee4`）。历史 inline 终端的滚动重绘逻辑改编自该版本，归属见[终端声明](../../crates/dsh-build-tui/licenses/NOTICE-xai-ratatui-inline)。`clipboard.rs`、`crates/dsh-build-tui/src/tui/input/route/composer.rs`、`model.rs` 和 `paste.rs` 参考了该版本的行为，未证实这四个文件复制了上游源码。测试文件 `crates/dsh-build-tui/tests/batch2_input_conveniences.rs` 和 `crates/dsh-build-tui/tests/ux_a5_paste.rs` 也引用了该版本。

两次提交的根 `LICENSE` 均为 Apache-2.0（`Copyright 2023-2026 SpaceXAI`），Git blob SHA 均为 `90b1793cf8eb2d6444863591e8405ecc707dc62d`，共 11,388 字节，与[归档许可](../../crates/dsh-build-tui/licenses/LICENSE-xai-grok-build-root)逐字节一致。两次提交及 `eb267fef` 均无根 `NOTICE`（HTTP 404）。

两次提交的嵌套许可与声明清单一致，包括 `xai-ratatui-inline/NOTICE`、`xai-ratatui-textarea/NOTICE`、`third_party/NOTICE` 和 `third_party/mermaid-to-svg/LICENSE`。`xai-grok-pager` 无独立限制性许可文件。

## 终端组件

[Cargo.toml](../../crates/dsh-build-tui/Cargo.toml)声明依赖范围和特性。[Cargo.lock](../../crates/dsh-build-tui/Cargo.lock)记录构建解析出的版本。

| 来源 | 版本或提交 | 使用范围 |
|---|---|---|
| [Ratatui](https://docs.rs/crate/ratatui/0.30.2) | `ratatui 0.30.2`、`ratatui-core 0.1.2`、`crossterm 0.29.0` | 界面绘制、输入和仓内终端层。 |
| [ratcn 运行时](https://github.com/kristoferlund/ratcn/tree/f684a9042188a51d332e99a7ad435841513c8602) | `f684a9042188a51d332e99a7ad435841513c8602` | 主题、组件、标签绘制及 Buffer 输入。只启用 `crossterm` 特性，与产品共用 Ratatui 和 Crossterm。 |
| [ratcn 早期样板](https://crates.io/crates/ratcn/0.1.0) | `0.1.0`，`e44a6084957e67866f3166a07c68d60ef238a300` | `/model` 样板和作用域标签布局参考 `crates/ratcn/src/components/tabs.rs`。保留的几何布局见[修改说明](../../crates/dsh-build-tui/licenses/NOTICE-ratcn-tabs.md)和 [MIT 许可](../../crates/dsh-build-tui/licenses/LICENSE-ratcn)。 |
| [ratatui-textarea](https://crates.io/crates/ratatui-textarea/0.9.4) | `0.9.4` | ratcn 的 `^0.9.3` 依赖。产品富输入使用 xAI TextArea。 |
| [unicode-width](https://crates.io/crates/unicode-width/0.2.3) | `0.2.3` | 产品和组件共用的显示宽度计算。 |

`xai-ratatui-inline` 已退出依赖。仓内 [terminal 模块](../../crates/dsh-build-tui/src/terminal/)保留源自 Ratatui 和 xAI 的逻辑。上游文件、哈希、补丁重放方法和 D01 至 D07 差异见[终端来源说明](../../crates/dsh-build-tui/provenance/README.md)。

## 依赖和许可证

项目使用 Apache-2.0，见 [LICENSE](../../LICENSE) 和 [NOTICE](../../NOTICE)。下列 Grok 组件以本地路径接入。

| 固定提交内的目录 | 本仓库目录 |
|---|---|
| `crates/codegen/xai-ratatui-textarea` | [third_party/xai-ratatui-textarea](../../third_party/xai-ratatui-textarea/) |
| `crates/codegen/xai-grok-markdown` | [third_party/xai-grok-markdown](../../third_party/xai-grok-markdown/) |
| `crates/codegen/xai-grok-markdown-core` | [third_party/xai-grok-markdown-core](../../third_party/xai-grok-markdown-core/) |

各 `Cargo.toml` 标出脱离上游工作区所需的改动。组件使用相邻目录依赖。输入框和 Markdown 与产品共用 Ratatui 和 Crossterm，Markdown core 只依赖解析器。已裁剪上游仅供开发时做模糊测试的目录 `third_party/xai-grok-markdown/fuzz/`。随仓库保留的源文件、资源和上游 `NOTICE` 与上游逐字节一致。`crates/dsh-build-tui` 下的 `cargo fmt --check` 检查项目 Rust 代码，第三方源码保留上游格式。

[许可证清单](../../crates/dsh-build-tui/licenses/)保存 Grok 组件的 Apache-2.0 许可、输入框的 `NOTICE` 和 Tokyo Night 主题归属。引入或更新上游代码时，清单需同步记录许可和修改。

| 生成阶段 | 随插件分发的文件 |
|---|---|
| [构建插件](../../packages/dsh-build-plugin/scripts/bundle-licenses.mjs) | `packages/dsh-build-plugin/lib/THIRD_PARTY_LICENSES.txt` 合并项目许可、来源声明和本地许可文本。 |
| [合并原生模块许可](../../packages/dsh-build-plugin/scripts/pack-notices.py) | `packages/dsh-build-plugin/native/CARGO_LICENSES.txt` 收录四个目标的外部 Cargo 依赖许可。`packages/dsh-build-plugin/native/COPYRIGHT-library.html` 来自同版 Rust 工具链的 `rust-docs`。 |

[构建脚本](../../packages/dsh-build-plugin/scripts/build-native.sh)按目标记录锁定的普通依赖、构建依赖、`rustc` 版本和模块 SHA-256。[CI 合包](../development.md#ci-合包)时，打包脚本用 `cargo tree` 和 `cargo metadata` 重算各目标依赖图，与 `DSH_NATIVE_GRAPHS` 下的记录逐一核对。相同的许可正文只收录一次，保留各自的包名、版本和文件名。本地 crate 的许可归入 `THIRD_PARTY_LICENSES.txt`。

napi-rs 的五个 crate 和 tui-scrollbar 的发布归档缺少仓库级许可文本。本地副本取自发布时记录的源码提交，分别见 [napi-rs](https://github.com/napi-rs/napi-rs/blob/956e4525fea6a676ea3680b711382f167b899af9/LICENSE)、[napi-sys](https://github.com/napi-rs/napi-rs/blob/679eb79f5cf3c7c6b2850f4ab46092126f23dc5c/LICENSE) 和 [tui-scrollbar](https://github.com/ratatui/tui-widgets/blob/f6da48a4804176d5a0966dea613a7cd78bd5fd5f/LICENSE-MIT)。
