# @dsh-build/tui

为 DeepSeek Harness（DSH）提供交互式终端界面，内置 Apple Silicon Mac 的原生模块。仅用于独立的终端 profile。请勿装入 Web 或后台服务使用的 profile，标准输出重定向时插件会退出宿主。

## 安装和启动

在可信项目目录的交互终端中检查环境。需要 Apple Silicon macOS、原生 arm64 Node.js `24.22.3`、DSH `0.3.0-rc.5` 和 pnpm `12.21.0`。

```sh
node -p "[process.platform, process.arch, process.version].join(' ')"  # darwin arm64 v24.22.3
dsh --version
pnpm --version
```

npm 12 默认拦截未经允许的安装脚本。即使 `pnpm --version` 能显示版本，DSH 添加插件时也可能报 `spawn ENOEXEC`。遇到这个错误，运行以下命令后重试。

```sh
npm rebuild --global --allow-scripts=pnpm pnpm
```

如果安装时加了 `--prefix <目录>`，把 `<目录>` 换成同一个路径，改用 `npm rebuild --global --prefix "<目录>" --allow-scripts=pnpm pnpm`。

如果要沿用装过旧版的 profile，请先运行 `dsh plugin --profile demo remove @dsh-build/plugin`，再安装 `@dsh-build/tui`，避免重复注册。将 `demo` 换成实际的 profile 名称。

公开试用版 [`@dsh-build/tui@0.1.0-alpha.0`](https://www.npmjs.com/package/@dsh-build/tui) 已发布到 npm。首次安装时，确认版本匹配并选择一个未使用的 profile 名称（以下用 `demo`）。

```sh
dsh plugin --profile demo add --save-exact @dsh-build/tui@0.1.0-alpha.0
dsh --profile demo
```

如已有可信的本地安装包，可在包所在目录将安装命令换成 `dsh plugin --profile demo add "file:$PWD/dsh-build-tui-0.1.0-alpha.0.tgz"`，再回到项目目录启动。

输入 `/display` 打开“消息显示”，按 Esc 返回，输入 `/quit` 退出。真实模型请求可能产生费用。再次启动时使用相同的 `DSH_HOME` 和 `dsh --profile demo`。

退出后可用 `dsh plugin --profile demo remove @dsh-build/tui` 卸载插件。

## 许可

项目许可证和版权声明在包根目录的 `LICENSE` 和 `NOTICE`。第三方许可见 `lib/THIRD_PARTY_LICENSES.txt`、`native/CARGO_LICENSES.txt` 和 `native/COPYRIGHT-library.html`。
