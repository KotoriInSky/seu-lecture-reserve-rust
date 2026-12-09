# AGENTS.md — Rust CLI 仓库 Agent 操作指南

> 给在本仓库工作的 AI Agent。仓库已有完整用户文档（`README.md` + `docs/`），本文件只补充 **Agent 操作要点**：环境基线、验证命令、安全不变量、危险区。
> 最后核对：2026-10-26，基线提交 `70f1241`（`main`，工作区干净，仅忽略 `target/`）。

## 0. 30 秒速览

- **项目**：东南大学讲座预约的 **Rust CLI 2.0.1**（edition 2024，GPL-3.0-only），交互 REPL + 参数化子命令；不是服务端，也不使用 Selenium。
- **入口**：`cargo run --release --locked` → `target/release/seu-lecture-reserve(.exe)`。无参数进 REPL（`seu ▸`，回车开菜单，`/` 命令，`Esc` 逐级返回）；子命令 `login`/`logout`/`list`/`watch`/`book`/`config`/`ocr`/`doctor`/`completions`/`version`（CLI 2.0 M1–M4 已完成，见 `docs/CLI_SPEC.md`，含 §11 实施后调整）。预约不再二次确认：目标确定（指定名称/`--id`/勾选完成）后有余票即提交；非交互运行 `book` 必须加 `--yes`（仅单场），`--fast` 须配 `--yes`。
- **流程**：菜单 → 账号（Windows DPAPI 保存/复用）→ 只读查询或选择预约 → 逐场 precheck → 取验证码 → OCR → 提交 → 以预约记录核验 → 输出报告。
- **文档分工**：`README`=编译运行；`docs/USER_GUIDE.md`=行为/筛选/存储；`docs/HTTP_PROTOCOL.md`=学校接口（2026-10-15 核实）；`docs/OCR_MODEL.md`=模型准备；`docs/LINUX.md`=WSL2；`docs/DEVELOPMENT.md`=开发与检查。**改行为要同步改对应文档。**
- **实测状态**：Windows 已完成真实预约核验（2026-10-21）；Linux/WSL2 覆盖原生编译、OCR、真实登录、只读查询，**真实预约未验证**；macOS 未测；短信二次认证与登录图形验证码分支未实测/未实现（图形验证码分支明确报错停止）。
- **本机基线**（Windows x64，rustc/cargo 1.99.0，2026-10-29）：`fmt`/`clippy`/`test`/`release build` 全绿；测试 **113 项**（84 单元 + 16 `tests/core.rs` + 13 `tests/cli.rs`；Linux 为 111 项，DPAPI 往返与 `login --check` 黑盒测试是 `cfg(windows)`）。

## 1. 行为边界

- 仅供个人预约使用；不代抢、不多账号、不批量/并发、不高频重试；遵守学校规定与 GPL-3.0 许可。
- 网络受限或代理异常时不要反复试探学校站点，先按 `USER_GUIDE` 排查。
- 未经用户明确要求，不运行任何会访问真实学校的命令（见 §6）。

## 2. 文件地图

| 路径 | 内容 | 关键点 |
| --- | --- | --- |
| `src/main.rs` | 只调用 `cli::main()` 并按返回值退出 | 唯一可执行入口 |
| `src/cli/` | `mod.rs` clap 定义与分发；`repl.rs` REPL 循环/`/` 命令/历史/补全；`tui.rs` 仿 Claude Code 输入框（布局与按键为纯函数，可单测）；`prompt.rs` `Prompt` trait（Esc→Back）；`commands.rs` login/logout/list/config；`book.rs` book；`wait.rs` watch/等待开放；`submit.rs` 唯一写路径（`LiveBackend`、`--fast` 回退、延迟复查）；`signal.rs` Ctrl+C 分阶段；`diag.rs` doctor/ocr；`log.rs` -v/--log-file 与脱敏；`interactive.rs` 菜单与菜单预约流程；`session.rs` 凭据/会话/每命令一次重认证；`exit.rs` 退出码；`output.rs` JSON | 交互与子命令共用 `session.rs`；退出码见 `docs/CLI_SPEC.md` §3.5 |
| `src/auth.rs` | 统一认证 CAS：RSA 加密、短信二次认证、302 `service` 解析、Cookie 会话、`SchoolClient`、`SessionExpired` | 不写明文凭据；`checked_response` 识别会话失效 |
| `src/api.rs` | `queryActivityList.do`、`queryMyActivityList.do`、`appiontCheck.do`、`vcode.do`、`addReservation.do` 的请求与解析 | 状态判定：可预约/未开放/预约已结束/名额已满/已预约/已取消 |
| `src/domain.rs` | `Lecture`、`Preferences`、`conflicts`、`selected_conflicts`、`filter_lectures` | 纯逻辑，最好写单测 |
| `src/batch.rs` | `Backend` trait、`SubmitOutcome`、`run_batch`（顺序预约、重试、核验、fail-closed） | 安全语义核心，改动最危险 |
| `src/ocr.rs` | `Recognizer`（onnx/vlm）；ONNX Runtime 加载、图片预处理、argmax + CTC 解码、4 位数字校验 | 不含模型文件 |
| `src/vlm.rs` | VLM 识别：`.env`/环境变量设置、请求构造、回复解析、HTTP 客户端 | 纯函数有单测；不得联网测试 |
| `src/schedule.rs` | 轮询节奏表、服务器时钟估算、时长/时刻解析 | 纯函数；30 分钟窗口与 500 次请求上限在此定义 |
| `src/config.rs` | `config.json` 模型/校验、键路径 get/set、`preferences.toml` 迁移、原子写 + `.bak`、`Store`（`-d`/`-c`） | 凭据永不进 `config.json`；`version`/`last_selected_ids` 只读 |
| `src/storage.rs` | Windows DPAPI 加解密 | 非 Windows 明确 `bail`，不落明文 |
| `tests/core.rs` | `ScriptedBackend` 模拟后端的 15 项行为测试 | 不得联网 |
| `tests/cli.rs` | 二进制黑盒测试（临时 `-d` 目录，stdin 为 null） | 不得联网；只跑不访问学校的命令 |
| `examples/check_connection.rs` | 只读真实连接检查 | **会真实登录**，谨慎运行 |
| `.github/workflows/check.yml` | CI：Windows + Ubuntu 上 fmt/clippy/test/build | 本地必须复现 |
| `.github/workflows/release.yml` | 推送 `v*` tag 时编译 Windows/Linux/macOS × x64/ARM64 并附到 Release | 手动运行可补已有 tag；会公开发布，Agent 不自行推 tag |

## 3. 构建与验证（提交前必须全绿）

```sh
cargo fmt -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

- 与 CI 完全一致；任一步失败即不可提交。本机 2026-10-26 全部通过。
- **始终加 `--locked`**。不要随手 `cargo update` 或改 `Cargo.lock`；确需升级依赖时先说明理由并跑全量检查。`ort` 精确锁定 `=2.0.0-rc.10`（load-dynamic），升级风险最高。
- 本机工具链：rustc/cargo 1.99.0（stable-x86_64-pc-windows-msvc）。edition 2024 要求 rustc ≥ 1.85；Windows 另需 VS C++ Build Tools，Linux 见 `docs/LINUX.md`。
- 冷编译约 30 s 级（本机，`target/` 已忽略）。WSL 下若源码在 `/mnt/e`，按 `docs/LINUX.md` 把 `CARGO_TARGET_DIR` 放到 Linux 文件系统。

## 4. 架构链（改代码前先走一遍）

`cli::main` → clap 解析 → `Store::resolve` + `Store::load`（`config.json`；必要时迁移 `preferences.toml`）→ REPL（菜单/`/` 命令）或子命令 → `Session`（先用已存会话，失效时才取凭据：DPAPI/终端/stdin）→ `SchoolClient::new(session.dpapi, network.system_proxy)` → `login()`（`getChiperKey` → RSA 加密 → `casLogin`；502 走短信；200 走 `loginRedirect`）→ `lectures()` / `bookings()` → `filter_lectures()` → `MultiSelect` → `Ocr::load()` → `run_batch()`（precheck → vcode → OCR → addReservation → 预约记录核验）→ 报告。

## 5. 安全关键不变量（禁止削弱）

1. **成功只以预约记录快照包含该 ID 为准**（`batch.rs` "verified in bookings"）；服务端 `code=0` + `datas=1` 只是前提。
2. 结果不确定（`Uncertain` / 核验失败）→ 标记"结果待核实"，**停止后续提交**，绝不自动重试写请求（`state_unknown`）。
3. 每批最多一次重新认证（单个 `reauthenticated` 预算）；再失败即 fail-closed。
   - `Backend::should_stop` 只在开始新场次前检查；进行中的提交必须完成并核验，`Ctrl+C` 不得中断写请求。所有提交都经 `cli/submit.rs::submit`，不要新增第二条写路径。
   - 待核实结果只允许追加**只读**的预约记录复查（约 4 秒后一次）；`--fast` 只在学校明确拒绝（`Failed`）且非名额已满/已结束/已预约时回退一次完整流程。
4. 所选讲座互相冲突时，提交前整体拒绝；已有预约（含线上）参与冲突检查；缓冲 0–1440 分钟。
5. 验证码重试有上限（`BatchOptions.captcha_retries`，主程序传 2 → 每场最多 3 次尝试）；OCR 只接受 4 位 ASCII 数字，**不补零、不纠正、不替换字符**。VLM 引擎（`src/vlm.rs`）同样：回复只去首尾空白，不从文本中抽取数字；接口失败按一次失败尝试计，不额外重试。
6. 凭据/会话：Windows 仅 DPAPI 加密写盘；非 Windows 仅内存，**禁止新增明文回退**。VLM 的 API Key 只从环境变量/用户自备的 `.env` 读取，程序不写入、不进 `config.json`、不打印。
7. 测试不得访问网络：用 fixture / `ScriptedBackend`；真实接口只通过 example（人工在场）。

## 6. 网络与真实接口（危险区）

- `cargo run --locked --example check_connection`：**真实登录 + 只读查询**，交互输入；仅在用户明确要求时运行。
- `--credentials-stdin`：仅从 stdin 读含 `card_number` / `password` 的 JSON，并强制内存会话；适合可信进程管道，避免密码进命令行/临时文件。
- 主程序 `cargo run --release` 会真实操作学校系统（含预约写入）；未获用户同意不得运行，也不要用脚本驱动这个交互式 TUI。离线检查 REPL 可用 `-d target\<临时目录> --no-history` 启动，只看横幅/状态行/`Ctrl+C` 退出，不输入 `/list`、`/login`、`/book`。
- 交互层新增提示一律走 `Prompt` trait（REPL 中自动用 `tui` 底部面板，其他情况用 inquire；单行输入用 `prompt::line`）；多选时 `Back` 不得提交。按用户 2026-10-29 要求已去掉提交前的二次确认，改为提交前打印 `submit_hint`；不要在没有用户要求时恢复或新增确认。
- 子命令 `login`、`list`、`watch` 会真实登录/查询（只读）；`book` 会写学校数据（`--dry-run` 除外）。均仅在用户明确要求时运行，`book --yes` 绝不由 Agent 自行运行。`config`、`version`、`logout`、`ocr`、`doctor`（不带 `--network`）、`completions`、`--help` 不联网，可用 `-d <临时目录>` 安全试跑；`doctor --network` 会访问学校入口一次。
- 入口 302 到 VPN 门户 = 网络/代理问题（按 `USER_GUIDE`、`docs/LINUX.md` 排查），不要循环重试。
- `ocr.engine = vlm` 时 `ocr test` 和预约会把验证码图片发到 `.env` 中的接口（第三方服务、可能计费）；Agent 不得自行用真实接口跑 `ocr test`。`ocr check`/`ocr path`/`doctor`（不带 `--network`）不联网。
- 验证码错误可能只返回 `code=-1` 文案；不要多设备/多会话同时取码，服务端验证码会互相失效。

## 7. OCR（仓库不含模型/运行库）

- `*.onnx`、`*.dll`、`*.so`、`*.dpapi`、`.local/` 均被 `.gitignore` 排除；准备步骤见 `docs/OCR_MODEL.md`（Python 3.11 venv：`ddddocr==1.6.1` + `onnxruntime==1.31.0`，导出 `common_old.onnx` 与 8210 类字符表，blank 在 0 号位；程序不固定类别数，只要求 blank 在 0 号位、其余标签非空不重复，加载时空白图推理一次校验输出类别数）。
- 输入 float32 `[1,1,64,W]`：RGB 等比缩放到高 64 → Lanczos3 → 灰度（Pillow 定点系数）/255；输出 `[T,1,C]`（默认 C=8210，须等于字符表项数），argmax + CTC 去重去 blank。
- 只接受 4 位 ASCII 数字；14 张标注样本实测 11 张正确（小样本，不能当线上成功率）。改预处理/解码必须重跑单测并在说明里写清与 Pillow 的对齐/偏差。
- `ort` 用 load-dynamic，运行时路径由菜单配置；移动运行库后需重新配置（保留同目录 providers DLL/SO）。

## 8. 数据与密钥

- Windows 数据目录 `%LOCALAPPDATA%\SEU\LectureReserve\data`：`config.json`（旧 `preferences.toml` 迁移后留 `.bak`）、`credentials.dpapi`、`session.dpapi`。`更换账号` 会更新凭据并删除旧会话；`logout [--all]` 删除会话（及凭据）。
- `config.json` 损坏时改名为 `config.json.invalid` 并重建默认值（`--config` 指定的 profile 损坏则直接报错、不改文件）。
- 会话文件损坏时主程序改名为 `session.invalid.dpapi` 再重新登录——这是预期行为，不要"修复"。
- Linux 配置 `~/.local/share/lecturereserve/config.json`（`XDG_DATA_HOME` 可覆盖），账号/Cookie 仅内存。
- 日志与错误信息不得打印密码、Cookie、短信验证码。新增日志一律走 `cli::log::{verbose,debug}`（自动 `redact`）；重定向报错只报告目标域名，不带查询串。`docs/HTTP_PROTOCOL.md` 已声明不记录个人数据——维持该约定。

## 9. 文档与事实源

- 行为/筛选/存储 → `docs/USER_GUIDE.md`；协议 → `docs/HTTP_PROTOCOL.md`；OCR → `docs/OCR_MODEL.md`；Linux/WSL → `docs/LINUX.md`；构建/结构 → `docs/DEVELOPMENT.md` + `README.md`。
- 协议/接口变更：同步 `HTTP_PROTOCOL.md`（写核实日期，不写个人数据），并补 `api.rs` fixture 单测。
- 平台覆盖变化：更新 `README.md` 的"平台"表和相关"待实测"清单。
- 不要夸大验证范围（例如把 Linux 真实预约写成已验证）；§0 的状态口径是准确的。

## 10. 常见任务 → 改动路径

| 任务 | 主要位置 | 必须配套 |
| --- | --- | --- |
| 新增筛选条件 | `domain::Preferences` + `filter_lectures` + `config::Filter` + `cli::FilterArgs` + `cli/interactive.rs` 菜单 | `tests/core.rs` 补测试（标题优先、可用性/冲突语义） |
| 解析新字段/新状态 | `api.rs` | fixture 单测 + `HTTP_PROTOCOL.md`；缺字段应报错而非默认值 |
| 改提交/核验逻辑 | `batch.rs` | `tests/core.rs`；不得削弱 §5 不变量 |
| 改登录/CAS | `auth.rs` | 单测 + `HTTP_PROTOCOL.md`；不得引入明文凭据落盘 |
| 改 OCR 预处理 | `ocr.rs` | 单测 + `OCR_MODEL.md`；说明与 Pillow 的差异 |
| 改存储/平台支持 | `storage.rs` / `config.rs` | 保持 fail-closed；同步 `docs/LINUX.md` |
| 发版本 | `Cargo.toml` + `Cargo.lock` + `README.md` | 跑 §3 全量检查；更新 README 版本号 |

## 11. 提交前检查清单

- [ ] §3 四条命令全绿（`--locked`）
- [ ] `git status` 不含凭据、`*.dpapi`、模型/DLL/SO、`target/`
- [ ] 行为变更已同步文档；协议变更已更新 `HTTP_PROTOCOL.md`
- [ ] 提交信息用英文简述意图（仓库风格：`Publish ...`、`Shorten ...`）
- [ ] 未获指示不推送；不 force push `main`
