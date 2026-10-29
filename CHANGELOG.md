# 更新日志

## 未发布（2.0.0 开发中）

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

### 破坏性变化

- 退出码细分：取消由 `0` 改为 `2`；登录失败 `3`、网络错误 `4`、无候选 `5`；参数错误仍为 `1`。
- 无终端时运行交互模式会明确报错（返回码 `1`）并提示可用子命令。
- 交互模式中 `Esc` 不再退出程序，查询/预约完成后回到提示符而不是退出。
- 配置文件格式由 TOML 改为 JSON；`ocr.dictionary` 改名为 `ocr.charset`。
