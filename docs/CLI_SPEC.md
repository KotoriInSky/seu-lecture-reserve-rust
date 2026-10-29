# CLI 2.0 执行规格（已确认）

状态：已实施（M1–M4 完成，2.0.0，2026-10-29）。实施后按使用反馈有一项调整，见 §11。  
目标版本：`2.0.0`  
日期：2026-10-26  
依据：需求澄清与 grill 轮次（Q1–Q31）；背景、备选方案与详细草图见 [CLI 重设计（RFC）](CLI_REDESIGN.md)。  
冲突时以本文件为准；本文件同时是实施与验收依据。

## 1. 定位与范围

- 个人桌面工具，**Windows 优先**；交互为主，参数化可用。
- 无参数进 REPL；带子命令走参数化模式，两者共用同一服务层与提交逻辑。
- 非目标：GUI、服务端、守护进程、计划任务、多账号、并发、批量代抢、验证码绕过、AI/自然语言交互。
- 安全不变量沿用 `AGENTS.md` §5：成功只认预约记录核验、结果不明即停止、验证码次数上限、冲突预检、凭据只走 DPAPI/内存。

## 2. 交互模型

- **入口**：无参数启动 → REPL，根提示符 `seu ▸`。
- **菜单保留**：裸回车（或 `/menu`）进入菜单；菜单用于发现功能与多选/确认；子级 `Esc` 返回上一级。
- **斜杠命令**：`/login` `/logout` `/list` `/book` `/watch` `/config` `/ocr` `/doctor` `/help` `/quit` `/menu`。
- **历史与补全**：`↑↓` 历史（持久化到 `<data>/history`，不含凭据）、`Tab` 补全命令/参数/配置键、`Ctrl+R` 历史搜索。
- **帮助**：`?` 上下文帮助；`--help` / `help <command>`。
- **Esc 语义**：逐级返回；根提示符 `Esc` 不退出（清空输入/提示）。
- **退出**：`/quit`、`exit`、`Ctrl+D`；根提示符两次 `Ctrl+C`。
- **Ctrl+C**：取消当前输入；提交批次阶段 `Esc` 禁用，`Ctrl+C` 延迟到当前场次核验完成后停止剩余场次。
- **非 TTY**：交互模式明确报错并给出子命令示例；参数化模式不依赖 TTY。
- **视觉**：本次不改主题/布局；仅保留 `ui` 配置占位，快捷键提示与状态栏按默认实现。

## 3. 命令与参数

### 3.1 全局参数

| 参数 | 说明 |
| --- | --- |
| `-d, --data-dir <DIR>` | 覆盖数据目录 |
| `-c, --config <FILE>` | 使用指定 JSON 配置文件（profile） |
| `--json` | stdout 单 JSON；人类信息走 stderr |
| `--no-color` | 关闭颜色（等同 `NO_COLOR=1`） |
| `-q, --quiet` | 省略常规输出，只保留错误与最终结果 |
| `-v, --verbose` | 展开日志（可重复；`-vv` 更详细；全部脱敏） |
| `--log-file <PATH>` | 额外写详细日志（默认关闭；自动脱敏） |
| `--no-status` | 关闭动态状态行 |
| `--no-input` | 禁止交互提示；需要确认时明确报错 |
| `-h, --help` / `-V, --version` | 帮助 / 版本 |

### 3.2 命令

```text
seu-lecture-reserve                         # REPL
seu-lecture-reserve login [--credentials-stdin] [--force] [--check]
seu-lecture-reserve logout [--all]
seu-lecture-reserve list [筛选参数] [--all|--candidates] [--json] [--save]
seu-lecture-reserve watch [筛选参数] [--interval 5s] [--until 19:00] [--timeout 30m] [--exit-on-open] [--json]
seu-lecture-reserve book (--id ID | --title TEXT...) [筛选参数]
                          [--ocr-model PATH --ocr-charset PATH --ocr-runtime PATH]
                          [--wait-open] [--wait-timeout 30m] [--poll-interval 5s]
                          [--captcha-retries 0-3] [--fast | --dry-run | --yes] [--json] [--save]
seu-lecture-reserve config path|show|get|set|unset|edit|init|reset|migrate ...
seu-lecture-reserve ocr check|test|path ...
seu-lecture-reserve doctor [--network] [--json]
seu-lecture-reserve help [COMMAND]
seu-lecture-reserve version
```

### 3.3 筛选参数（list/watch/book 共用）

| 参数 | 配置键 |
| --- | --- |
| `--title <TEXT>`（可重复） | `filter.titles` |
| `--category <TEXT>`（可重复） | `filter.categories` |
| `--campus <TEXT>`（可重复） | `filter.campuses` |
| `--online <true\|false>` | `filter.online` |
| `--offline <true\|false>` | `filter.offline` |
| `--buffer-minutes <0-1440>` | `filter.buffer_minutes` |
| `--proxy` / `--no-proxy` | `network.system_proxy` |

### 3.4 互斥与约束

- `--fast` 必须与 `--yes` 同时出现；单独出现报错（退出码 1）。
- `--dry-run` 与 `--yes` 互斥。
- `--json` 隐含 `--no-input`；无 `--yes` 时遇到确认需求报错。
- `--wait-open` 可与交互模式组合：等待结束、有余票后直接提交（见 §11）。
- 不提供 `--card-number` / `--password`；凭据只走交互或 `--credentials-stdin`。

### 3.5 退出码

| 码 | 含义 |
| --- | --- |
| `0` | 成功 / 正常结束 |
| `1` | 参数、配置或内部错误 |
| `2` | 用户取消（Esc / Ctrl+C / 确认否） |
| `3` | 登录失败或会话不可恢复 |
| `4` | 网络或代理错误 |
| `5` | 筛选后无可用候选 / 目标不在列表 |
| `6` | 结果待核实（未自动重试，需人工核对） |
| `7` | 多场中部分失败（成功场次已核验） |

### 3.6 JSON 输出

- `--json` 时 stdout 只有一个 JSON 文档；日志、进度、颜色全部走 stderr。
- 字段 `snake_case`；时间 RFC 3339；状态提供机器码 + 人类文案。
- 只新增字段视为兼容；删除/改名为破坏性变更。

## 4. 配置模型

- **单一事实源**：`<data>/config.json`；`--config FILE` 可指定其他 JSON（参数 profile）。
- **顶层分组**：`version`、`filter`、`network`、`booking`、`ocr`、`output`、`ui`、`last_selected_ids`；键 `snake_case`。
- **优先级**：CLI flags > 配置文件 > 内置默认值；文件选择 `--config` > `SEU_CONFIG` > 默认路径。
- **环境变量**：`SEU_DATA_DIR`、`SEU_CONFIG`、`NO_COLOR`、`SEU_NO_HISTORY`；凭据不读环境变量。
- **`--save`**：把本次 CLI 覆盖写回当前配置；白名单 `filter/network/booking/ocr/output/ui`；**永不写** `--yes`、`--json`、凭据、`last_selected_ids`；写入前校验，原子替换 + `.bak`。
- **旧配置迁移**：首次交互询问；非 TTY 自动迁移；成功写 `config.json` 并备份 `preferences.toml.bak`；拒绝则本次只读 `preferences.toml`，`config set`/`--save` 拒绝并提示迁移，下次启动再问。
- **配置损坏**：改名 `config.json.invalid`，用默认值重写，提示可从 `.bak` 恢复；不阻塞启动。
- **凭据**：不进入 `config.json`；Windows 仅 DPAPI，其他平台仅内存。

## 5. 抢课 / 等待策略

### 5.1 到点触发

- 解析 `queryActivityList.do` 返回的 `YYKSSJ`（开放时间）与 `xtdqsj`（服务器当前时间），新增 `Listing` 字段；用服务器时间校正本机钟差。
- 混合触发：精确 sleep 到开放时刻 → 到点前 1 秒做一次校验 → 未开放时按节奏兜底轮询。

### 5.2 轮询节奏（确认值）

| 距开放时间 T | 间隔 |
| --- | --- |
| T > 10 分钟 | 60s |
| 10–5 分钟 | 15s |
| 5–1 分钟 | 5s |
| 60–10 秒 | 1s |
| 最后 10 秒 | 0.5s |
| 开放后 0–10 秒 | 0.5s，最多 20 次 |
| 开放后 10–60 秒 | 1s，最多到 60 秒 |

硬约束：始终单并发；单次运行总请求 ≤ 500；等待窗口 ≤ 30 分钟。`--fast` 验收目标：服务器开放时刻 → submit POST ≤ 2 秒（P95，含 OCR）；普通模式 ≤ 5 秒。

### 5.3 快速路径 `--fast`

- 仅 `--yes` 下生效；跳过 `appiontCheck.do`，直接 vcode → OCR → submit。
- `CaptchaRejected`：沿用现有 3 次验证码上限。
- `Failed`（原因不是名额已满/已结束/已预约）：回退一次完整流程（precheck → submit）。
- `Uncertain`、网络错误：立即停止，不重试写请求。
- 成功仍以预约记录核验为准。

### 5.4 预热与本地耗时

- 启动即加载 OCR 模型；复用 HTTP 连接；提前拉列表、缓存目标 WID 与开放时间。
- **不预取验证码**（Q12=a）；验证码到提交时再取。

### 5.5 自动提交范围

- v2 自动提交只允许**单目标**。
- 多目标顺序提交后置，不并发、不多账号。

### 5.6 无人值守

- `--yes` 即允许离开（不加 `--unattended` 双开关）。
- 只输出最终结果（每场 1 行 + 汇总）；不响铃、不弹 Toast、不写 report 文件、不推送。
- 程序结束前暂停等待按键，避免双击启动时窗口自动关闭。

### 5.7 结果待核实

- `run_batch` 标记待核实后，额外延迟 3–5 秒做一次只读预约记录查询；出现则改判成功，否则维持待核实、停止、退出码 `6`。

## 6. 输出与日志

默认 `normal` 输出模板：

```text
东南大学讲座预约 · 交互模式
✓ 会话有效 · 代理:开 · OCR:就绪
当前 6 场讲座，5 条已有预约
  1. …（列表必须保留）
19:00:03 可预约（0/150）→ 继续
[成功] 【线上】示例讲座 — verified in bookings
完成：1 成功 / 0 失败 / 0 待核实
```

- 省略：HTTP 阶段、OCR 每次识别、验证码重试细节、会话续期、每 5 秒轮询明细（这些进 `-v` / `-vv`）。
- 默认不写日志文件；`--log-file` 才落盘，追加写、大小上限、自动脱敏。
- 任何级别都不输出密码、Cookie、短信验证码、会话文件内容。
- `--json` 与人类输出彻底分离；`-q` 只保留错误与最终结果。
- 尊重 `NO_COLOR` / `--no-color`；80 列内可读；重定向时状态行退化为逐行输出。

## 7. 工程约束

- 版本 `2.0.0`；破坏性变化：`Esc` 语义、退出码细分、配置格式（TOML → JSON）。
- 依赖：`clap` 4（derive）、`rustyline`；dev：`assert_cmd`/`predicates`；M3：`ctrlc`。
- 保持 `--locked`；新增依赖需改 `Cargo.lock` 并跑全量检查（`fmt` / `clippy -D warnings` / `test` / `build --release`）。
- Windows 是唯一验收目标；Linux 保持编译与 CI 绿，新交互功能不在 Linux 验收。
- 测试不联网；交互层用 `Prompt` trait 做无 TTY 单测；配置迁移/`--save`/CLI 解析/JSON 快照必须有测试。
- 文档同步：`README`、`USER_GUIDE`、`CLI_USAGE`、`DEVELOPMENT`、`AGENTS`、CHANGELOG。

## 8. 里程碑

| 阶段 | 内容 |
| --- | --- |
| **M1** | `config.json` + 迁移；`config` 子命令；`--save`/`--config`；`login --check`；`list [--json]`；退出码；无参数暂保留现有交互 |
| **M2** | REPL：根提示符、`/` 命令、历史/补全、`Esc` 栈、菜单入口 |
| **M3** | `watch`、`book --wait-open/--fast/--yes/--dry-run`、校时与轮询、信号处理、无人值守 |
| **M4** | `doctor`、`ocr test`、completions、打磨；2.0.0 发布与文档全量同步 |

每阶段完成标准：全量检查绿；对应手工验收通过；文档同步；无网络测试。

## 9. 默认项（对话中未单独指定，按此执行）

- 迁移备份：`preferences.toml.bak`；损坏配置：`config.json.invalid`。
- 历史文件：`<data>/history`；`--no-history` 可关闭；不记录凭据。
- 帮助语言：命令/参数名英文，说明中文。
- 7 点场景默认假设用户可能离开，`--yes` 结束暂停按键生效。
- 轮询表与请求上限按 §5.2；实测后可只调整“最后 10 秒”档。
- `--fast` 回退一次为默认。

## 10. 后续版本（不在 2.0.0）

- 多目标自动提交/顺序调度。
- Windows Toast / 文件 report / webhook 通知。
- UI 视觉主题改版与用户设计稿落地。
- 验证码预取实验。
- macOS 支持与 Linux 新功能验收。

## 11. 实施后调整（2026-10-29，用户确认）

- **取消提交前二次确认**：交互模式与终端中的 `book` 在目标确定后（指定名称、`--id`/`--title`，或多选完成）有余票即直接提交，只打印一行提示；去掉“修改上次的筛选偏好？”。非交互运行（`--json`、`--no-input`、非 TTY）仍必须 `--yes`，`--yes` 仍只允许单个目标。
- **指定即选择**：给出名称/`--id`/`--title` 时不再弹多选；目标互相冲突时整批拒绝。
- **`login` 总是重新认证**：`--force` 仅保留兼容；`--check` 只检查已保存会话。
- **等待反馈**：等待与 `watch` 时底部显示原地刷新的状态行（非 TTY 时每分钟一行）。
- 以上覆盖 §2、§3.4、§5.6 中与确认相关的描述；安全不变量（核验、待核实即停、验证码上限、冲突预检、凭据存储）不变。

