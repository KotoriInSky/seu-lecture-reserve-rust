# 更新日志

## 2.0.2（2026-12-09）

- 新增可选的 VLM 验证码识别：`ocr.engine = vlm` 时通过 OpenAI 兼容的 Chat Completions 接口识别，配置只从环境变量和 `.env` 读取（`OPENAI_API_KEY`、`OPENAI_BASE_URL`、`SEU_VLM_MODEL`、`SEU_VLM_REASONING_EFFORT` 等），可设置推理强度；也接受 `OPENAI_API_BASE`、`OPENAI_MODEL`、`MODEL_NAME`、`REASONING_EFFORT` 等常见变量名。回复仍须正好是 4 位数字，接口失败按一次验证码失败计。`book --ocr-engine`、`ocr check`/`ocr test`、`doctor` 与底栏均已支持；菜单项改名为 `配置验证码识别`。
- OCR 不再固定 8210 类字符表：任意大小的 CTC 字符表（blank 在第 0 位、其余非空且不重复）都可加载，可使用 dddd_trainer 等自训模型。加载时用空白图推理一次，模型输出类别数与字符表不一致时直接报错。
- 新增 [OCR 配置速查](docs/OCR_SETUP.md)：三平台准备步骤、更换模型与模型来源。
- 推送 `v*` tag 时自动编译 Windows / Linux / macOS 的 x64 与 ARM64 版本并附到 Release。

## 2.0.1（2026-12-07）

### 校外 VPN 登录

- 业务请求被重定向到 `vpn.seu.edu.cn` 时视为会话失效，触发每命令一次的重新认证；`doctor` 把 VPN 重定向报告为正常登录路径。
- 入口跳到 aTrust 门户时改走门户的"校内人员"统一认证入口，并接受 VPN 网关作为 CAS 回跳目标。
- 未装 aTrust 客户端时按浏览器流程（2026-11-11 核实）完成门户登录、`reportEnv`、`authCheck`/`accessCheck`，再回到网关验证页并完成 ehall 自身的 CAS 登录；重新登录保留统一认证的受信任设备 Cookie，不再每次要求短信验证码。
- 本程序走这条 aTrust 路径的真实登录尚待实测。

### REPL 输入框

- 新增仿 Claude Code 的边框输入框：命令/选项/配置键弹出补全、底部快捷键与登录/代理/OCR 状态栏，历史与 rustyline 文件格式共用。
- 用终端滚动区域把输入框固定在底部，命令输出在上方滚动；所有退出路径（含 `Ctrl+C`）恢复全屏滚动。
- 选择、多选、文本、密码等提问都在底部面板中显示，并给出输入示例。
- 终端过窄、非 TTY、`TERM=dumb` 或 `ui.prompt=simple` 时回退为单行提示。

## 2.0.0（2026-10-29）

### M1 · 参数化子命令与 JSON 配置

- 新增子命令：`login [--check|--force|--credentials-stdin]`、`logout [--all]`、`list [--candidates|--all] [--save]`、`config path|show|get|set|unset|edit|init|reset|migrate`、`version`；`--help` / `--version` 现在生效。
- 新增全局参数 `-d/--data-dir`（`SEU_DATA_DIR`）、`-c/--config`（`SEU_CONFIG`）、`--json`、`-q/--quiet`、`--no-input`。
- 配置改为 `config.json`（JSON 单一事实源，写入前校验、原子替换并保留 `.bak`）；旧 `preferences.toml` 首次启动时迁移并备份为 `preferences.toml.bak`。
- 交互菜单与子命令共用会话逻辑：已保存会话有效时不再要求凭据。
- `list --json` 输出机器可读状态码、名额与开放/截止时间。

### M2 · 交互 REPL

- 无参数启动进入 `seu ▸` 提示符：回车或 `/menu` 打开菜单；`/book`、`/list`、`/login`、`/logout`、`/config`、`/ocr`、`/status`、`/help`、`/clear`、`/version`、`/quit` 等斜杠命令与子命令共用参数。
- `Esc`/`Ctrl+C` 在菜单与提示中返回上一级，不再退出程序；编辑偏好中途返回会放弃改动；确认页返回等于"否"。根提示符 `Esc` 清空输入，连按两次 `Ctrl+C` 或 `Ctrl+D`、`/quit` 退出。
- 操作完成后回到提示符，登录会话在本次运行中复用；命令出错不退出程序。
- 命令历史保存到数据目录 `history`（只记录识别出的 `/` 命令；`--no-history`/`SEU_NO_HISTORY` 关闭），`Tab` 补全命令、参数与配置键，`Ctrl+R` 搜索历史；未知命令给出相似建议。
- 交互模式不接受 `--json`。

### M3 · 监控、等待开放与参数化预约

- 新增 `watch`（只读监控，状态变化才输出）与 `book`（`--id`/`--title`、`--wait-open`、`--wait-timeout`、`--poll-interval`、`--captcha-retries`、`--dry-run`、`--yes`、`--fast`、`--ocr-*`、`--save`）；交互模式支持 `/watch` 与带参数的 `/book`（始终确认）。
- 等待开放改为按 `YYKSSJ` 与服务器时间 `xtdqsj` 校时，按距开放时间分档轮询（60s → 0.5s），开放前 1 秒必查；单线程、单次运行最多 500 次请求、窗口最长 30 分钟。菜单预约流程同样使用。
- `book --yes` 只允许单个目标；`--fast` 必须配 `--yes`，首次跳过预约检查，学校明确拒绝（非满员/结束/已预约）时回退完整流程一次。
- 结果待核实时约 4 秒后只读复查一次预约记录，出现即改判成功；否则返回码 `6`；存在失败返回 `7`。
- `Ctrl+C`：等待中停止等待；提交中当前场次核验后停止、剩余场次跳过；其他时候退出（返回码 `2`）。
- 从单独的控制台窗口运行子命令时，结束前等待回车。

### M4 · 自检、OCR 工具、日志与补全

- 新增 `doctor [--network]`：本地检查数据目录、配置、DPAPI、凭据、会话、OCR、代理；`--network` 对学校入口做一次只读探测并检查已保存会话，能指出被重定向到的域名。
- 新增 `ocr path|check|test --image`；交互模式 `/doctor`、`/ocr …` 同步可用。
- 新增 `-v`/`-vv` 与 `--log-file`（追加写、5 MB 轮换、自动脱敏）；`output.verbosity`/`output.log_file` 生效。
- 新增 `completions <shell>`。
- 学校接口返回 3xx 时报错附带跳转目标域名，便于区分网络门户/VPN 拦截。
- 版本号改为 2.0.0。
- 交互模式改为仿 Claude Code 的底部输入框：固定在窗口最底部、只有上方滚动（终端滚动区域），带边框输入、`/` 弹出带说明的命令列表（↑↓ 选择、Tab 补全、回车执行）、底栏显示快捷键与状态；窄终端或 `ui.prompt=simple` 时回退为单行提示符（灰色行内提示）。菜单、多选、确认、文本设置、账号密码与短信验证码也在底部面板中回答，光标始终在底部；设置项附输入样例。
- 入口或业务接口被重定向到学校 VPN 网关 `vpn.seu.edu.cn` 时，视为需要登录：自动沿重定向链完成统一认证并重新登录一次，不再报 307。

### M3 之后的调整（按使用反馈）

- 等待开放和 `watch` 时终端底部显示原地刷新的状态行（当前状态、距开放、查询次数、停止方式）。
- 指定了讲座名称（或 `book --id/--title`）时不再弹出多选，匹配到的场次即目标；互相冲突时整批拒绝。
- 去掉 `修改上次的筛选偏好？` 和提交前的二次确认，改为提交前打印一行提示后直接提交；OCR 提前到登录前加载。非交互运行 `book` 仍须 `--yes`。
- `login` / `/login` 总是重新走统一认证；`--force` 保留为兼容参数，`--check` 只检查已保存会话。

### 破坏性变化

- 退出码细分：取消由 `0` 改为 `2`；登录失败 `3`、网络错误 `4`、无候选 `5`；参数错误仍为 `1`。
- 无终端时运行交互模式会明确报错（返回码 `1`）并提示可用子命令。
- 交互模式中 `Esc` 不再退出程序，查询/预约完成后回到提示符而不是退出。
- 配置文件格式由 TOML 改为 JSON；`ocr.dictionary` 改名为 `ocr.charset`。
