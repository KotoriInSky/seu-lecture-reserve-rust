# 更新日志

## 未发布（2.0.0 开发中）

### M1 · 参数化子命令与 JSON 配置

- 新增子命令：`login [--check|--force|--credentials-stdin]`、`logout [--all]`、`list [--candidates|--all] [--save]`、`config path|show|get|set|unset|edit|init|reset|migrate`、`version`；`--help` / `--version` 现在生效。
- 新增全局参数 `-d/--data-dir`（`SEU_DATA_DIR`）、`-c/--config`（`SEU_CONFIG`）、`--json`、`-q/--quiet`、`--no-input`。
- 配置改为 `config.json`（JSON 单一事实源，写入前校验、原子替换并保留 `.bak`）；旧 `preferences.toml` 首次启动时迁移并备份为 `preferences.toml.bak`。
- 交互菜单与子命令共用会话逻辑：已保存会话有效时不再要求凭据。
- `list --json` 输出机器可读状态码、名额与开放/截止时间。

### 破坏性变化

- 退出码细分：取消由 `0` 改为 `2`；登录失败 `3`、网络错误 `4`、无候选 `5`；参数错误仍为 `1`。
- 无终端时运行交互模式会明确报错（返回码 `1`）并提示可用子命令。
- 配置文件格式由 TOML 改为 JSON；`ocr.dictionary` 改名为 `ocr.charset`。
