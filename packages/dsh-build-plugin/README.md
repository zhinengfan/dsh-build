# @dsh-build/plugin

这个 Cordis 插件为 DeepSeek Harness（DSH）提供终端界面。本地包包含 JavaScript 入口和 Apple Silicon Mac 的 Rust 原生模块。试装需要交互终端、Node.js `24.22.3` 和 DSH `0.3.0-rc.5`。DSH 提供宿主依赖。安装包清单中的其他依赖可能需要联网。

## 在独立 profile 中试装

真实请求可能消耗配额或产生费用。不要在消息、终端输出或截图中暴露密钥。

在 Bash 或 zsh 运行以下检查。第一条应输出 `darwin arm64 v24.22.3`，第二条应输出 `0.3.0-rc.5`。版本不符或命令失败时停止。

```sh
node -p "[process.platform, process.arch, process.version].join(' ')"
dsh --version
```

进入保存 `.tgz` 的目录，整段运行以下命令。记下打印的 `DSH_HOME`。子 Shell 退出后，当前窗口的原配置不变。

```sh
(
	test -f dsh-build-plugin-0.0.1.tgz || exit 1
	DSH_HOME=$(mktemp -d) || exit 1
	test -n "$DSH_HOME" && test -d "$DSH_HOME" || exit 1
	export DSH_HOME || exit 1
	printf 'DSH_HOME=%s\n' "$DSH_HOME" || exit 1
	dsh plugin --profile demo add "file:$PWD/dsh-build-plugin-0.0.1.tgz" || exit 1
	dsh --profile demo
)
```

试装使用新建的 DSH 配置。进入界面后，用 `/model` 核对供应商和模型。需要授权时用 `/login`。独立数据目录不能限制工具对当前项目的访问。

## 重开或卸载

临时目录可能被系统清理。先确认上次打印的目录和其中的 `profiles/demo` 仍在。把下列命令中的路径换成该目录的绝对路径。不要重新创建临时目录，也不要省略 `DSH_HOME`，否则会操作另一份配置。

- 通过上面的环境检查后，用 `DSH_HOME="/上次的目录" dsh --profile demo` 重开。
- 退出界面，确认无需保留的只是插件后，用 `DSH_HOME="/上次的目录" dsh plugin --profile demo remove @dsh-build/plugin` 卸载。删除数据目录前另行保存需要的会话和设置。

## 许可

项目许可证和版权声明在包根目录的 `LICENSE` 和 `NOTICE`。第三方许可见 `lib/THIRD_PARTY_LICENSES.txt`、`native/CARGO_LICENSES.txt` 和 `native/COPYRIGHT-library.html`。
