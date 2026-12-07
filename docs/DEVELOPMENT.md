# 开发说明

项目使用 Rust edition 2024，通过 `Cargo.lock` 固定依赖。需要 Rust stable、rustfmt 和 clippy。Windows 使用 MSVC 工具链及 Visual Studio C++ Build Tools；Ubuntu 安装 `build-essential`。

## 检查和构建

```sh
cargo fmt -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

自动化测试使用模拟响应，不连接学校，也不会产生预约。GitHub Actions 在 Windows 和 Ubuntu 上运行这些检查。

输出位于 `target/release/`。Windows 文件名为 `seu-lecture-reserve.exe`，Linux 为 `seu-lecture-reserve`。推送 `v*` tag 时，`.github/workflows/release.yml` 在原生 runner 上编译以下目标并附到同名 Release（压缩包内含可执行文件、README、CHANGELOG、LICENSE，另附 `SHA256SUMS.txt`）：

| 目标 | Runner |
| --- | --- |
| `x86_64-pc-windows-msvc` | `windows-latest` |
| `aarch64-pc-windows-msvc` | `windows-11-arm` |
| `x86_64-unknown-linux-gnu` | `ubuntu-22.04`（glibc 2.35） |
| `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` |
| `aarch64-apple-darwin` | `macos-latest` |
| `x86_64-apple-darwin` | `macos-latest`（交叉编译，不做运行冒烟） |

已有 tag 可在 Actions 页手动运行该工作流并填写 tag，产物会追加（同名覆盖）到对应 Release；不填 tag 只生成构建产物。不提供 musl 静态版本：`ort` 以 load-dynamic 方式在运行时加载 ONNX Runtime。

## 真实接口检查

```sh
cargo run --locked --example check_connection
```

该示例只登录和查询。Windows 默认读取主程序保存的加密凭据；Linux 在终端询问账号和密码。

示例另有 `--credentials-stdin` 参数，从标准输入接收含 `card_number` 和 `password` 的 JSON，并强制使用内存会话。主程序的等价入口是 `login --credentials-stdin`。

## 项目结构

| 文件 | 内容 |
| --- | --- |
| `src/main.rs` | 入口，调用 `cli::main` 并返回退出码 |
| `src/cli/mod.rs` | clap 参数定义、全局上下文与分发 |
| `src/cli/commands.rs` | `login`/`logout`/`list`/`config` 子命令 |
| `src/cli/repl.rs` | REPL 循环、`/` 命令解析、历史文件、补全数据；选择输入框或 rustyline 单行模式 |
| `src/cli/tui.rs` | 仿 Claude Code 的输入框：编辑状态与按键（纯函数）、布局（纯函数）；底部固定行 + DECSTBM 滚动区域，`restore_terminal` 在所有退出路径恢复整屏滚动 |
| `src/cli/prompt.rs` | `Prompt` 抽象：`Esc`/`Ctrl+C` → `Step::Back`；测试用脚本化实现 |
| `src/cli/interactive.rs` | 菜单、偏好/OCR 编辑、讲座多选、菜单预约流程 |
| `src/cli/book.rs` | `book` 子命令：目标解析、等待、演练、确认 |
| `src/cli/submit.rs` | 唯一写路径：`LiveBackend`（含 `--fast` 回退一次）、`run_batch`、待核实延迟复查、结果与退出码 |
| `src/cli/wait.rs` | `watch` 与等待开放：请求预算、服务器时钟、状态变化输出 |
| `src/cli/signal.rs` | `Ctrl+C` 分阶段处理：普通阶段退出、等待阶段停止、提交阶段当前场次核验后停止 |
| `src/cli/diag.rs` | `doctor` 自检与 `ocr path/check/test` |
| `src/cli/log.rs` | `-v`/`--log-file` 与脱敏 |
| `src/schedule.rs` | 轮询节奏、服务器时钟估算、时长/时刻解析（纯函数） |
| `src/cli/session.rs` | 凭据、会话与每条命令一次的重新认证；REPL 中跨命令复用 |
| `src/cli/output.rs`、`src/cli/exit.rs` | JSON 输出、错误分类与退出码 |
| `src/auth.rs` | 统一认证和 Cookie 会话 |
| `src/api.rs` | 业务请求及响应解析 |
| `src/domain.rs` | 筛选和时间冲突 |
| `src/batch.rs` | 顺序预约、重试和结果核验 |
| `src/ocr.rs` | 图片预处理、ONNX 推理和 CTC 解码 |
| `src/config.rs` | `config.json` 模型、校验、键路径读写、旧 TOML 迁移与原子写入 |
| `src/storage.rs` | DPAPI 加密存储 |
| `tests/core.rs` | 模拟后端业务测试 |
| `tests/cli.rs` | 二进制黑盒测试（帮助、退出码、配置与迁移；不联网） |

模型与运行库的准备方法见 [OCR 配置](OCR_MODEL.md)。

CLI 交互与参数化子命令的已确认执行规格见 [CLI 2.0 执行规格](CLI_SPEC.md)，背景与详细草案见 [CLI 重设计（RFC）](CLI_REDESIGN.md)。
