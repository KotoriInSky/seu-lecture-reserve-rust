# CLI 交互与参数化重设计（RFC）

状态：草案（决策已确认；执行规格与验收以 [CLI_SPEC.md](CLI_SPEC.md) 为准，本文件保留背景与详细方案）  
目标版本：`2.0.0`  
日期：2026-10-26  
影响范围：`src/main.rs` 及其交互层；`src/batch.rs`、`src/api.rs`、`src/auth.rs` 的安全语义不变。

## 0. 摘要（TL;DR）

把 CLI 拆成**两种入口、一套能力**：

- **交互模式**（无子命令）：借鉴 Claude Code 的终端习惯——常驻会话、`/` 斜杠命令、`↑↓` 历史、`Tab` 补全、状态栏；**`Esc` 逐级返回上一级**，不再一按就退出。
- **参数化模式**（带子命令）：所有交互里能选的配置和参数，都有对应的 flags，例如 `list --json`、`book --title ... --wait-open`、`config set filter.buffer_minutes 15`、`ocr test --image captcha.png`；写操作默认仍要确认。
- **配置即参数**：所有参数统一落在 JSON 配置文件（`config.json`）里；CLI flags 单次覆盖，`--save` 把本次覆盖回写；旧的 `preferences.toml` 首次启动自动迁移。
- **输出可调**：默认只给必要信息；`-q` 可省略日志/进度，`-v` 展开细节，`--log-file` 才落盘；`--json` 时人类输出全部让位到 stderr。
- **展示可定制**：界面布局、符号、颜色与文案由你提供设计稿，主题通过 `ui` 配置落地（§4.10），不硬编码在业务代码里。

约束：预约写操作的安全语义不变——成功只认预约记录核验、结果不明立即停止、验证码次数上限、冲突预检、凭据只走 DPAPI/内存；不新增无人值守/定时/并发能力。

## 1. 背景：1.0.0 的现状

| 现状 | 痛点 |
| --- | --- |
| 主程序无子命令、无参数，`--help` / `--version` 被忽略，直接进菜单 | 无法查看帮助，无法脚本化 |
| 执行一次查询/预约后退出；只有配置类菜单会回主菜单 | 想提前挂着等开放只能停在主菜单，且没有任何状态反馈 |
| `Esc` / `Ctrl+C` 一律取消并退出整个程序（`main()` 捕获 `InquireError`） | 误按即退出，无法返回上一级 |
| 参数只能进菜单改，写进 `preferences.toml` | 没有 JSON 配置、没有 `--save`、也没有可复用的参数文件；改一项要穿越多层菜单 |
| 输出/日志不可调：所有步骤都打印，没有 quiet 与日志文件开关 | 脚本里噪声大，想看细节时又不够 |
| 界面样式硬编码在 `main.rs` 的 `inquire` 调用里 | 无法参与设计，换主题要改代码 |
| 无 TTY 时直接以 `操作未完成：...` 退出 | 在脚本、IDE 任务、管道里像“闪退”，难以排查 |
| 非交互凭据只有 `examples/check_connection --credentials-stdin` | 主程序没有对应的非交互入口 |
| 工作区已有一个临时的“目标未开放时轮询”实现（未提交） | 需求真实存在，但应收敛为正式命令（`watch` / `book --wait-open`） |

## 2. 目标与非目标

### 目标

1. **交互体验**：持久会话；`Esc` 逐级返回；`Ctrl+C` 取消当前输入；历史、补全、状态栏与帮助可发现。
2. **参数化**：筛选、代理、OCR、缓冲、等待、确认策略、输出格式都可从 CLI 表达；提供 `--json` 供脚本消费。
3. **配置即参数**：单一 JSON 配置文件 + CLI 覆盖 + `--save` 回写 + `--config` 参数文件；每个可配置项都有 `config` 子命令与 flags。
4. **输出可调**：默认简洁；`-q`/`-v`/`--log-file`/`--no-status` 按需；`--json` 与人类输出彻底分离。
5. **展示可控**：默认主题可以被用户设计稿替换，样式走配置（`ui`），不硬编码。
6. **非 TTY 可用**：无终端时给出明确错误与替代命令，而不是闪退；子命令模式不依赖 TTY。
7. **安全不变量不削弱**：见 §6.1；`src/batch.rs` 的核验/停止逻辑保持原样。
8. **Windows / Linux 行为一致**：差异只在凭据持久化（DPAPI vs 内存）。
9. **可测试**：交互层与业务层分离，`Esc`/取消路径可在无 TTY 的单测中覆盖。

### 非目标

- 不做 GUI、服务端、守护进程、计划任务（cron / 任务计划程序）。
- 不做多账号、并发、批量代抢、验证码绕过。
- 不引入 AI / 自然语言交互（只借鉴终端交互习惯）。
- 不改变学校接口与协议（`docs/HTTP_PROTOCOL.md` 不变）。
- 不保存明文凭据，不把密码放进命令行参数或历史记录。

## 3. 设计原则

1. **安全第一**：写操作默认必须人工确认；非交互提交必须显式 `--yes`；不确定状态绝不自动重试。
2. **人机双模**：交互是默认；每个交互动作都有等价的参数化命令（§5.9 映射表）。
3. **配置即参数**：每个可配置项都有“JSON 键 + CLI flag + `config` 子命令”三件套；单次覆盖与持久化分离。
4. **向后兼容**：无参数仍进交互模式；旧 `preferences.toml` 首次启动自动迁移；`examples/check_connection` 保留至少一个版本。
5. **展示与逻辑分离**：布局、符号、颜色、提示文案来自 `ui` 配置与用户设计稿，渲染层不写死业务分支。
6. **可测试**：交互层抽象成 `Prompt` trait，`Esc → Back` 可单测；CLI 解析、配置合并、退出码、JSON 序列化全部可单测；测试不联网。
7. **可发现**：`--help`、`?`、`/help`、状态栏提示、错误信息都带“下一步怎么做”。
8. **最小依赖**：只新增有明确收益的依赖（§7.4），升级 `Cargo.lock` 需说明理由并跑全量检查。

## 4. 交互体验设计（Claude Code 风格）

### 4.1 两种入口

```sh
seu-lecture-reserve                 # 无子命令：交互模式（菜单 + 斜杠命令）
seu-lecture-reserve list --json     # 有子命令：参数化模式
seu-lecture-reserve --help          # 子命令与全局参数帮助
```

- 交互模式要求 stdin 与 stdout 都是 TTY；否则给出明确错误（§4.8）。
- 参数化模式**永不**进入菜单；需要人工确认时会明确询问（除非 `--yes` 或 `--no-input`）。

### 4.2 从 Claude Code 借鉴什么

| Claude Code 习惯 | 本工具对应 |
| --- | --- |
| 常驻 REPL | 交互模式常驻，直到 `/quit`、`Ctrl+D` 或 `exit` |
| `Esc` 中断/退出当前动作 | `Esc` = 返回上一级 / 取消当前输入，不退出程序 |
| `Ctrl+C` 取消当前输入 | 清空当前输入；根层连按两次退出 |
| `/` 斜杠命令 | `/login` `/list` `/book` `/config` `/ocr` `/doctor` `/help` `/quit` |
| `↑` 历史、`Tab` 补全 | 命令历史（持久化）、命令/参数/配置键补全 |
| 状态栏 | `[已登录] [代理:关] [OCR:就绪]` + 快捷键提示 |
| `--help` / 子命令帮助 | 每个子命令独立帮助与示例 |
| 非交互 `-p` 模式 | 子命令 + `--json` + 明确退出码 |

### 4.3 层级与 `Esc` 规则

层级：**主菜单** → **子菜单（设置 / OCR / 预约流程）** → **提示/确认/等待**。

每个提示返回统一的 `Action`：

| 输入 | 行为 |
| --- | --- |
| `Esc` | `Back`：返回上一级；根菜单按 `Esc` 只提示“已在主菜单”，**不退出**（避免误退出） |
| `Ctrl+C` | 取消当前输入（清空缓冲区）并回到当前层级的入口，等同 `Back` |
| `Ctrl+D`（空闲命令行） | `Quit` |
| `/quit`、`exit`、`q`（根层） | `Quit` |
| 根层空行 `Ctrl+C` 两次 | `Quit` |

补充规则：

- 配置编辑中途 `Esc`：丢弃未保存的改动并返回，打印“已放弃更改”。
- 确认页 `Esc` = 放弃本次提交并返回，不发送任何写请求。
- 提交批次阶段（`run_batch`）禁用 `Esc`；`Ctrl+C` 由信号处理接管（§7.3），避免打断写请求造成状态不明。
- 等待/监控阶段 `Esc` = 停止等待并返回主菜单，只读，不产生写请求。

### 4.4 键位表

| 场景 | 按键 | 行为 |
| --- | --- | --- |
| 菜单/选择 | `↑` `↓` | 移动光标 |
| 菜单/选择 | `Enter` | 确认 |
| 菜单/选择/输入 | `Esc` | 返回上一级（根层提示，不退出） |
| 菜单/选择 | `Ctrl+C` | 取消并回当前层级入口 |
| 根命令行 | `Ctrl+D` | 退出 |
| 根命令行 | `↑` `↓` | 命令历史 |
| 根命令行 | `Tab` | 补全命令 / 参数名 / 配置键（M2 起） |
| 根命令行 | `Ctrl+R` | 反向搜索历史（依赖行编辑器，M2 起） |
| 任意 | `?` | 当前上下文帮助 |
| 任意 | `Ctrl+L` | 清屏 |
| 等待中 | `Esc` 或 `Ctrl+C` | 停止等待，回主菜单 |
| 写操作确认 | `Esc` | 放弃，不提交 |

### 4.5 界面草图

主菜单（带面包屑与状态栏）：

```text
东南大学讲座预约 · 交互模式        /help 查看命令

  主菜单
  ❯ 查询并选择讲座预约
    只读查询讲座
    修改筛选与网络偏好
    配置 OCR 文件
    更换账号
    退出

  [未登录] [代理:关] [OCR:未配置]        Esc 返回 · Ctrl+C 取消 · ? 帮助
```

配置子菜单：

```text
  主菜单 › 设置 › 筛选条件

  ❯ 指定讲座完整名称
    讲座类别
    校区
    包括线上讲座
    包括线下讲座
    场次间缓冲分钟数
    返回上一级

  [Esc] 返回 · [Enter] 保存
```

等待开放（正式化的轮询，替代工作区里的临时实现）：

```text
  主菜单 › 预约 › 等待开放

  ⏳ 18:59:05  未开放（0/150）  【线上】示例讲座
     刷新间隔 5s · 已等待 4m12s · 最多 30m      [Esc] 停止等待
```

### 4.6 斜杠命令集

| 斜杠命令 | 等价子命令 | 说明 |
| --- | --- | --- |
| `/login` `/logout` | `login` / `logout` | 登录 / 清除会话 |
| `/list` | `list` | 只读列表 |
| `/book` | `book` | 预约流程（交互确认） |
| `/watch` | `watch` | 只读监控目标状态 |
| `/config` | `config` | 设置子菜单，等同 `config get/set/edit` |
| `/ocr` | `ocr` | OCR 检查/测试 |
| `/doctor` | `doctor` | 环境与网络自检 |
| `/help` `/quit` | `help` / 退出 | 帮助 / 退出 |
| `/clear` | — | 清屏（不改变会话） |

未知命令给出相似建议（`/lst` → “是否想输入 `/list`？”）。

### 4.7 历史与补全

- 命令历史保存在数据目录 `history`（纯文本、逐行、权限尽量收紧），**绝不记录**密码、短信验证码、Cookie。
- `--no-history` / 环境变量 `SEU_NO_HISTORY=1` 可关闭；`/clear-history` 可清除。
- 补全范围：斜杠命令、子命令、参数名、配置键、已知讲座标题（只在 `/book` 上下文）。
- 无行编辑器时退化为普通输入框（`inquire::Text`），不影响功能。

### 4.8 非 TTY 行为

交互模式下若 stdin 或 stdout 不是终端：

```text
错误：交互模式需要真实终端（当前 stdin/stdout 被重定向）
可改用参数化命令：
  seu-lecture-reserve list --json
  seu-lecture-reserve book --title "..." --wait-open --json
  seu-lecture-reserve --help
退出码：1
```

参数化模式不要求 TTY；需要确认而环境无输入时，错误提示改用 `--yes` 或 `--dry-run`。

### 4.9 颜色与终端兼容

- 尊重 `NO_COLOR` 与 `--no-color`；`TERM=dumb` 自动关闭颜色与动态状态行。
- Windows Terminal 与 conhost 都需手工验收（`Esc`、`Ctrl+C`、方向键、清屏）。
- 动态状态行只在 TTY 下刷新；重定向时改为每个间隔打印一行。

### 4.10 展示设计（由用户主导）

**可以，而且建议由你来定。** 交互层只负责状态与动作，展示走独立渲染层；只要设计稿能表达状态和信息层级，不需要改业务代码。

你提供任一种即可：ASCII 草图、终端截图、绘图，或口述。至少要覆盖这些状态：

| # | 状态 | 必须出现的元素 |
| --- | --- | --- |
| 1 | 启动 / 主菜单 | 程序名、当前登录/代理/OCR 状态、菜单项、按键提示 |
| 2 | 子菜单 / 面包屑 | 当前位置、返回提示、可编辑项、默认值 |
| 3 | 文本输入 | 标签、默认值、校验错误、`Esc` 返回提示 |
| 4 | 密码 / 短信验证码 | 不回显、重试提示、`Esc` 返回 |
| 5 | 单选 / 多选 | 选中符号、序号、标题、时间、已选数量 |
| 6 | 确认页（写操作） | 明确“要做什么”、场次数、是否写学校数据、默认“否” |
| 7 | 等待开放 | 目标、当前状态、刷新间隔、已等待时长、停止方式 |
| 8 | 提交进度 | 当前场次、第几/共几、每场状态 |
| 9 | 结果报告 | `[成功]/[失败]/[跳过]/[结果待核实]`、原因、后续建议 |
| 10 | 错误 | 错误码、简短原因、下一步命令 |
| 11 | 帮助 / `?` | 当前上下文命令与快捷键 |
| 12 | JSON 模式 | 无装饰；人类信息走 stderr |
| 13 | 非 TTY | 明确错误 + 替代命令 |
| 14 | 窄终端（80 列）/ 无颜色 / conhost | 降级布局仍可读 |

设计令牌（落到 `config.json` 的 `ui` 段，默认值可覆盖）：

```json
"ui": {
  "theme": "default",
  "breadcrumbs": true,
  "status_bar": true,
  "glyphs": { "prompt": "❯", "selected": "●", "unselected": "○", "waiting": "⏳", "success": "✓", "error": "✗", "back": "←" },
  "colors": { "accent": "cyan", "success": "green", "warning": "yellow", "error": "red", "muted": "bright_black" },
  "layout": { "max_width": 100, "list_rows": 12, "compact": false },
  "keys_hint": "Esc 返回 · Ctrl+C 取消 · ? 帮助"
}
```

不管设计成什么样都要满足：

- 颜色只是辅助：成功/失败/等待必须同时有符号或文字（可访问性、`NO_COLOR`、conhost）。
- 80 列内可读；窄终端自动折行或隐藏次要列。
- 确认页必须显示“要做什么、影响几场、是否写学校数据”。
- JSON 模式不输出任何装饰；动态状态行在重定向时退化为逐行日志。
- Windows Terminal 与 conhost 都要验收。

实现方式：

- `interactive/render.rs` 读取 `ui` 配置；颜色、符号、布局全部来自配置或主题 JSON。
- `inquire` 的 `RenderConfig` 可覆盖 prompt 前缀、帮助文案等；状态栏/等待行用 ANSI 自行渲染（`crossterm` 是 inquire 的底层依赖，必要时显式引入）。
- 设计稿落地后更新本文 §4.5 草图与文档截图；换设计不需要改提交逻辑。

## 5. 参数化 CLI 设计

### 5.1 语法总览

```text
seu-lecture-reserve [GLOBAL OPTIONS] [COMMAND] [OPTIONS]
```

无 `COMMAND` 时进入交互模式。全局参数可放在子命令前后（`clap` 的 `arg_required_else_help = false`，无参数不打印帮助而是进交互）。

### 5.2 命令总览

| 命令 | 作用 | 是否有写操作 |
| --- | --- | --- |
| `login` | 登录、验证会话、可接收 stdin 凭据 | 只写本地凭据/会话 |
| `logout` | 清除本地会话（可选连凭据一起） | 只写本地 |
| `list` | 列出讲座（含状态/名额），支持 JSON | 只读 |
| `watch` | 持续监控目标讲座开放状态 | 只读 |
| `book` | 预约指定讲座（默认人工确认） | **会写学校数据** |
| `config` | 查看/修改本地配置 | 只写本地 |
| `ocr` | 检查/离线测试 OCR 配置 | 只读 |
| `doctor` | 环境、凭据、会话、网络自检 | 只读 |
| `help` | 帮助（可 `help <command>`） | 无 |
| `version` | 版本信息 | 无 |

### 5.3 全局参数

| 参数 | 说明 |
| --- | --- |
| `-d, --data-dir <DIR>` | 覆盖数据目录（主要供测试与便携使用；DPAPI 仍绑定当前 Windows 用户） |
| `-c, --config <FILE>` | 使用指定 JSON 配置文件（可存多套参数 profile）；CLI flags 仍可覆盖其中字段 |
| `--json` | 机器可读输出；stdout 只输出一个 JSON 文档，日志/进度走 stderr |
| `--no-color` | 关闭颜色（等同 `NO_COLOR=1`） |
| `-q, --quiet` | 省略常规日志/状态，只输出错误与最终结果 |
| `-v, --verbose` | 展开步骤日志（可重复：`-v` 详细、`-vv` 调试；所有级别都脱敏） |
| `--log-file <PATH>` | 额外把详细日志写入文件（默认关闭；自动脱敏；建议放在数据目录外） |
| `--no-status` | 关闭动态状态行/等待刷新行（`--json` 与 `-q` 下自动关闭） |
| `--no-input` | 禁止任何交互提示；缺少信息或需要确认时以明确错误退出 |
| `--save` | 把本次命令行覆盖回写到当前配置文件（白名单键，见 §5.6.2）；`list/watch/book/config` 支持 |
| `-h, --help` | 帮助（现在真的有效） |
| `-V, --version` | 版本（如 `seu-lecture-reserve 2.0.0`） |

### 5.4 可复用的筛选参数组

`list` / `watch` / `book` 共用；未提供的参数回退到生效的 JSON 配置（`--config` 指定文件或默认 `config.json`）：

| 参数 | 对应 JSON 键 | 说明 |
| --- | --- | --- |
| `--title <TEXT>`（可重复） | `filter.titles` | 完整标题精确匹配；给出后忽略类别/校区（沿用现有语义） |
| `--category <TEXT>`（可重复） | `filter.categories` | 精确匹配 |
| `--campus <TEXT>`（可重复） | `filter.campuses` | 精确匹配 |
| `--online <true\|false>` | `filter.online` | 是否包含线上 |
| `--offline <true\|false>` | `filter.offline` | 是否包含线下 |
| `--buffer-minutes <0-1440>` | `filter.buffer_minutes` | 场次间缓冲 |
| `--proxy` / `--no-proxy` | `network.system_proxy` | 是否走系统代理 |

这三个命令都支持 `--save`：把本次命令行覆盖合并写回当前配置文件（白名单键：`filter.*`、`network.*`、`booking.*`、`ocr.*`、`output.*`；**不写** `--yes`、`--json`、凭据和内部状态）。`--save` 与 `--dry-run` 可组合，便于“先看效果再保存”。

> 安全提示：不提供 `--card-number` / `--password`。账号密码只走交互提示或 `--credentials-stdin`，避免进入命令行历史与进程列表。

### 5.5 各命令详解

#### `login`

```text
seu-lecture-reserve login [--credentials-stdin] [--force] [--check]
```

- 默认：有有效会话时直接提示“已登录”；无会话时交互输入一卡通号/密码（短信二次认证按现有流程提示）。
- `--credentials-stdin`：从 stdin 读 `{"card_number":"...","password":"..."}`，强制内存会话，不读写 DPAPI 会话/凭据（把示例程序的能力正式化）。
- `--force`：忽略现有会话重新认证。
- `--check`：只验证当前会话是否有效（做一次只读列表探测），不保存新凭据。
- 退出码：`0` 成功；`3` 认证失败；`4` 网络/代理失败；`1` 参数错误。

#### `logout`

```text
seu-lecture-reserve logout [--all]
```

- 默认只删除会话文件（`session.dpapi`），保留 DPAPI 凭据。
- `--all` 同时删除凭据（等价于“忘记账号”）；幂等，不存在的文件不报错。
- Linux 上会话只存在内存，命令为无操作并提示。

#### `list`

```text
seu-lecture-reserve list [筛选参数] [--all | --candidates] [--json]
```

- 默认打印全部讲座（与现“只读查询讲座”一致），包含状态、已约/总名额、时间、地点、线上标记。
- `--candidates`：只显示按筛选与冲突规则得到的可预约候选。
- `--json`：见 §5.8。
- 只读，不触发预检/验证码/提交。

#### `watch`

```text
seu-lecture-reserve watch [筛选参数]
  [--interval 5s] [--until 19:00 | --timeout 30m]
  [--exit-on-open] [--bell] [--json]
```

- 只读轮询，默认每 5 秒刷新；只打印状态变化与当前状态，避免刷屏。
- `--until HH:MM`：等到当天该时刻（本地时区）为止；与 `--timeout` 二选一。
- `--exit-on-open`：目标全部变为可预约时退出（退出码 `0`）；默认持续监控直到 `Esc`/`Ctrl+C`/到达 `--until`。
- 目标筛选后为空时退出码 `5`；网络/认证错误 `3`/`4`。
- 轮询下限 5 秒、默认上限 30 分钟，避免高频请求。

#### `book`

```text
seu-lecture-reserve book (--id <ID> | --title <TEXT>...)
  [筛选参数]
  [--ocr-model <PATH>] [--ocr-charset <PATH>] [--ocr-runtime <PATH>]
  [--wait-open] [--wait-timeout 30m] [--poll-interval 5s]
  [--captcha-retries 0-3]
  [--dry-run | --yes] [--json]
```

- 目标选择：`--id` 精确；`--title` 精确匹配（与交互筛选一致，可重复）。
  - 交互模式：匹配多场时进入多选；
  - `--yes`（非交互）：匹配必须唯一，否则报错并提示改用 `--id` 或缩小标题，**不做模糊猜测**。
- OCR 路径可用 `--ocr-*` 临时覆盖配置，只影响本次运行，不回写配置文件。
- 默认流程：登录 → 取列表/已有预约 → 冲突检查 → 最终确认 → 逐场提交 → 按预约记录核验 → 报告。
- `--wait-open`：目标未开放时轮询并反馈（正式化当前工作区实现），开放后继续；等待期间 `Esc`/`Ctrl+C` 可安全停止。
- `--dry-run`：只做登录、列表、筛选、本地冲突检查，打印“将提交哪些场次”，不调用 `appiontCheck.do`、不取验证码、不提交（退出码 `0`）。
- `--yes`：跳过最终确认（非交互提交的唯一方式），但仍保留核验与“不确定即停止”；与 `--dry-run` 互斥。
- `--captcha-retries <0-3>`：本场验证码额外重试次数，默认 2（即最多 3 次），上限 3，不可再放宽。
- `--poll-interval <5s..>`：等待刷新间隔，下限 5 秒。
- 退出码：`0` 全部核验成功；`5` 无可用候选；`6` 存在“结果待核实”；`7` 部分失败；`2` 用户取消；`3`/`4` 认证/网络错误。
- **不会**自动重试失败的写请求，也不会在结果不明时继续提交后续场次。

#### `config`

```text
seu-lecture-reserve config path [--json]
seu-lecture-reserve config show [--json]
seu-lecture-reserve config get <KEY> [--json]
seu-lecture-reserve config set <KEY> <VALUE> [--push VALUE] [--remove VALUE] [--clear] [--force]
seu-lecture-reserve config unset <KEY>
seu-lecture-reserve config edit [--config FILE]
seu-lecture-reserve config init [--force]
seu-lecture-reserve config reset [<KEY> | --all] [--force]
seu-lecture-reserve config migrate [--from preferences.toml] [--dry-run]
```

- 默认配置文件：`<data>/config.json`；`-c/--config <FILE>` 可指向另一份 JSON（参数 profile）。
- KEY 使用点号路径，完整键见 §5.6.1：`filter.titles`、`filter.categories`、`filter.campuses`、`filter.online`、`filter.offline`、`filter.buffer_minutes`、`network.system_proxy`、`booking.captcha_retries`、`booking.wait_open`、`booking.wait_timeout_seconds`、`booking.poll_interval_seconds`、`ocr.model`、`ocr.charset`、`ocr.runtime`、`output.color`、`output.verbosity`、`output.log_file`、`ui.*`。
- 列表键：`config set filter.titles --push "标题"` / `--remove "标题"` / `--clear`。
- 写入前校验：缓冲 `0–1440`、验证码重试 `0–3`、轮询间隔 `≥5s`、颜色/日志级别枚举；`ocr.*` 路径默认检查存在性（`--force` 跳过）；临时文件 + 原子替换，并保留 `config.json.bak`。
- `config edit`：用 `$EDITOR`/`$VISUAL`（Windows 回退 `notepad`）打开 JSON；保存后做完整校验，失败则恢复 `.bak` 并提示。
- `config migrate`：从 `preferences.toml` 导入（映射见 §5.6.1），旧文件备份为 `preferences.toml.bak`；首次启动检测到旧文件且无 `config.json` 时自动执行。
- `--json` 输出结构化配置（不含凭据）。

#### `ocr`

```text
seu-lecture-reserve ocr check [--json]
seu-lecture-reserve ocr test --image <PATH> [--json]
seu-lecture-reserve ocr path [--json]
```

- `check`：按配置加载模型、字符表、ONNX Runtime，验证输入输出形状（离线）。
- `test`：对指定验证码图片做一次离线识别，输出 4 位结果或明确错误；用于准备阶段自检。
- `path`：打印三个路径及是否存在。
- 不联网，不需要登录。

#### `doctor`

```text
seu-lecture-reserve doctor [--network] [--json]
```

检查项：

| 检查 | 说明 |
| --- | --- |
| 数据目录 | 是否存在、可写；Windows DPAPI 是否可用 |
| 配置 | `config.json` 能否解析、字段是否合法、是否仍待从 `preferences.toml` 迁移 |
| 凭据/会话 | 能否解密（不会打印内容）、会话是否有效（可选） |
| OCR | 三个文件是否存在、能否加载 |
| 网络（`--network`） | 单次只读探测学校入口；不重试、不轮询 |
| 代理 | 当前 `use_system_proxy` 与环境代理设置 |

任一失败给出修复建议与退出码；只读，不提交。

#### `help` / `version`

```text
seu-lecture-reserve help [COMMAND]
seu-lecture-reserve version
```

`help` 与 `--help` 等价；`version` 与 `-V` 等价，输出程序版本（可选带 git commit）。

#### `completions`（M4，可选）

```text
seu-lecture-reserve completions <bash|zsh|fish|powershell>
```

### 5.6 配置模型与优先级

#### 5.6.1 单一 JSON 配置

`<data>/config.json`（`-c/--config` 可换路径）：

```json
{
  "version": 1,
  "filter": {
    "titles": [],
    "categories": [],
    "campuses": [],
    "online": true,
    "offline": true,
    "buffer_minutes": 0
  },
  "network": { "system_proxy": false },
  "booking": {
    "captcha_retries": 2,
    "wait_open": false,
    "wait_timeout_seconds": 1800,
    "poll_interval_seconds": 5
  },
  "ocr": { "model": "", "charset": "", "runtime": "" },
  "output": { "color": "auto", "verbosity": "normal", "log_file": null },
  "ui": {
    "theme": "default",
    "breadcrumbs": true,
    "status_bar": true,
    "glyphs": {},
    "colors": {},
    "layout": {},
    "keys_hint": null
  },
  "last_selected_ids": []
}
```

- **凭据不进入该文件**；仍在 DPAPI / 内存。
- `version` 用于未来迁移；未知字段保留（编辑时不丢弃）。
- `last_selected_ids` 是内部状态，`config` 命令只读（避免手改破坏预选语义）。
- 旧 `preferences.toml` 字段映射：

| 旧 TOML | 新 JSON |
| --- | --- |
| `preferences.titles` | `filter.titles` |
| `preferences.categories` | `filter.categories` |
| `preferences.campuses` | `filter.campuses` |
| `preferences.enable_online` | `filter.online` |
| `preferences.enable_offline` | `filter.offline` |
| `buffer_minutes` | `filter.buffer_minutes` |
| `use_system_proxy` | `network.system_proxy` |
| `ocr.model` / `ocr.dictionary` / `ocr.runtime` | `ocr.model` / `ocr.charset` / `ocr.runtime` |
| `last_selected_ids` | `last_selected_ids` |

#### 5.6.2 覆盖、回写与参数文件

- **配置文件选择**：`--config` > `SEU_CONFIG` > 默认 `<data>/config.json`。
- **字段覆盖优先级**：`CLI flags` > 配置文件 > 内置默认值。
- **`--save`**：把本次 CLI 覆盖合并写回当前配置文件。白名单：`filter.*`、`network.*`、`booking.*`、`ocr.*`、`output.*`、`ui.*`；**永不写入** `--yes`、`--json`、凭据、`last_selected_ids`。写入前校验，失败则整次保存拒绝。
- **参数文件（profile）**：把一套参数存成 JSON，用 `--config book-night.json` 复用；`--save` 就地更新它。适合“今晚抢这个讲座”“平时只读”两套配置。
- **一次性与持久化分离**：不加 `--save` 只影响本次运行；加 `--save` 才落盘，避免随手一条命令改掉长期配置。

#### 5.6.3 其他优先级与边界

- 环境变量：`SEU_DATA_DIR`（等同 `--data-dir`）、`SEU_CONFIG`（等同 `--config`）、`NO_COLOR`、`SEU_NO_HISTORY`。
- 凭据不参与优先级：只来自交互输入或 `--credentials-stdin`，不读环境变量、不写 JSON。
- `--json` 隐含 `--no-input`；无 `--yes` 时遇到确认需求即报错。

### 5.7 退出码

| 码 | 含义 |
| --- | --- |
| `0` | 成功 / 正常结束（含“无操作”） |
| `1` | 参数、配置或内部错误 |
| `2` | 用户取消（`Esc` / `Ctrl+C` / 确认选“否”） |
| `3` | 登录失败或会话不可恢复 |
| `4` | 网络或代理错误 |
| `5` | `book` / `watch` 筛选后无可用候选，或目标不在列表 |
| `6` | 预约结果待核实（必须人工核对，未自动重试） |
| `7` | 多场中部分失败（成功场次已核验） |

> 与 1.0.0 相比：取消从 `0` 变为 `2`，错误从统一 `1` 细分为 `1/3/4/...`。这是脚本可用的前提，会在 README 与 CHANGELOG 中说明。

### 5.8 JSON 输出契约

- `--json` 时 stdout 只输出一个 JSON 文档；人类日志、进度、颜色走 stderr。
- 字段 `snake_case`；时间用 RFC 3339；新增字段视为兼容，删除/改名视为破坏性变更。
- 状态用机器码 + 人类文案双字段，避免解析中文。

`list --json` 示例：

```json
{
  "generated_at": "2026-10-26T19:00:05+08:00",
  "lectures": [
    {
      "id": "sample",
      "title": "【线上】示例讲座",
      "category": "人文与科学素养系列讲座_其他",
      "campus": "九龙湖校区",
      "location": "腾讯会议",
      "start": "2026-10-27T18:30:00+08:00",
      "end": "2026-10-27T20:30:00+08:00",
      "online": true,
      "status_code": "not_open",
      "status_text": "未开放",
      "seats": { "booked": 0, "total": 150 },
      "reservable": false
    }
  ],
  "bookings": []
}
```

`book --json` 示例：

```json
{
  "results": [
    { "id": "sample", "title": "【线上】示例讲座", "status": "success", "reason": "verified in bookings" }
  ],
  "summary": { "success": 1, "failed": 0, "skipped": 0, "uncertain": 0 }
}
```

错误输出：stderr 为 `{"error":{"kind":"network|auth|usage|uncertain","message":"...","hint":"..."}}`。

### 5.9 交互提示 → CLI 参数映射

| 交互提示 | 参数化方式 |
| --- | --- |
| 本次操作（主菜单） | 子命令：`login` / `list` / `book` / `watch` / `config` / `ocr` / `doctor` |
| 一卡通号 / 统一认证密码 | `login`（交互输入）或 `login --credentials-stdin` |
| OCR 三个路径 | `config set ocr.model|ocr.charset|ocr.runtime <PATH>` 或 `--ocr-*`（`book` 支持直接传入覆盖） |
| 指定讲座完整名称 | `--title`（可重复） |
| 讲座类别 / 校区 | `--category` / `--campus` |
| 包括线上 / 线下 | `--online true|false` / `--offline true|false` |
| 场次间缓冲分钟数 | `--buffer-minutes` |
| 通过系统代理访问学校 | `--proxy` / `--no-proxy` |
| 修改上次的筛选偏好？ | 参数化模式不需要；直接由本次参数决定，缺省读配置文件 |
| 多选讲座 | 交互模式保留；非交互用 `--id` 或唯一的 `--title` |
| 开始预约确认 | 默认确认；`--yes` 跳过（显式风险） |
| 验证码重试次数 | `--captcha-retries`（0–3） |
| 未开放时等待 | `--wait-open` + `--wait-timeout` + `--poll-interval` |
| 数据目录 | `--data-dir` / `SEU_DATA_DIR` |
| 配置持久化 | `config set` / `config edit` / `--save` / `--config` |
| 日志/进度信息 | `-q` 省略、`-v` 展开、`--log-file` 落盘、`--no-status` 关状态行 |

### 5.10 日志与输出策略

| 级别 | 内容 | 开关 |
| --- | --- | --- |
| quiet | 仅错误 + 最终结果 | `-q` / `--quiet` |
| normal（默认） | 关键步骤一行、列表、结果报告；不打印调试细节 | 默认 |
| verbose | 每步操作、请求阶段、等待刷新明细（已脱敏） | `-v` |
| debug | 内部状态与重试原因（仍脱敏） | `-vv` 或 `--log-file` |

- 默认**不写日志文件**、不打印时间戳；只有 `--log-file <PATH>` 才落盘（追加写、文件大小上限、权限收紧）。
- 所有级别都不输出密码、Cookie、短信验证码、会话文件内容（§6.4）。
- `--json`：stdout 仅 JSON，人类可读信息全部走 stderr；`-q` 与 `--json` 同时存在时以 `--json` 为准。
- `--no-status` 关闭动态状态行（等待/刷新）；重定向或 `TERM=dumb` 下自动退化为逐行输出。
- 进度/等待信息可省略：`-q` 下只剩最终结果，适合脚本；交互模式下默认保留一行状态。

## 6. 安全语义

### 6.1 不变量映射（AGENTS §5）

| 现有不变量 | 新设计如何保持 |
| --- | --- |
| 成功只以预约记录快照包含该 ID 为准 | 交互与 `book` 都复用 `run_batch`，不新增第二条提交路径 |
| `Uncertain` / 核验失败 → 标记待核实并停止后续提交，不自动重试写请求 | 保持不变；JSON 中 `status: "uncertain"`，退出码 `6` |
| 每批最多一次重新认证 | `run_batch` 与读取层逻辑不变 |
| 所选冲突整体拒绝；已有预约参与冲突检查 | 提交前仍调用 `selected_conflicts` / `filter_lectures` |
| 验证码尝试上限 | 保持默认 2 次重试（最多 3 次），CLI 上限定为 3，不能放宽 |
| 凭据/会话：Windows 仅 DPAPI；非 Windows 仅内存 | 参数化模式同样遵守；`--credentials-stdin` 仍是内存会话 |
| 测试不联网 | CLI 单测/集成测试用 `ScriptedBackend` 与假数据 |

### 6.2 写操作的确认规则

- `book` 默认：显示计划 → 人工确认 → 执行。`Esc`/`否` = 不发送写请求。
- `--yes`：唯一允许跳过确认的方式，必须显式给出；在 README/USER_GUIDE 中标注风险。
- `--dry-run`：绝不提交；可与 `--json` 组合输出计划。
- 交互模式不提供“本次一律不再询问”的开关；`--yes` 只属于参数化模式。

### 6.3 中断与信号

- 阶段划分：读取阶段可随时 `Esc`/`Ctrl+C` 停止；写阶段（`run_batch` 中）不响应 `Esc`。
- 写阶段收到 `Ctrl+C`：由信号处理置停止标志，**当前场次完成核验后**再停止剩余场次，并输出已核验结果；不中断进行中的 HTTP 请求。
- 无法拦截的强杀（关窗口/任务管理器）：下次启动先 `list` / 只读查询核对已有预约，再决定是否重试。
- Windows/Linux 行为一致；实现使用跨平台信号库（M3 引入，见 §7.4）。

### 6.4 凭据与输出脱敏

- 不新增 `--password` / `--card-number` 参数。
- 历史文件只存命令，不存凭据；`--credentials-stdin` 的内容不落盘、不进历史。
- `-v` 日志必须隐藏 Cookie、密码、短信验证码、会话文件内容；只打印状态码与 URL 路径（不含查询串中的敏感字段）。
- `--json` 输出同样不含凭据。

### 6.5 轮询限制

- 最小间隔 5 秒；默认最长 30 分钟；`watch` 与 `book --wait-open` 共用同一套限流。
- 单请求顺序执行，不并发；不做多设备/多会话取验证码。
- 达到 `--until` / `--timeout` 后以明确提示停止，不自动继续预约。

## 7. 技术方案

### 7.1 模块划分

```text
src/
  main.rs                  # 入口：Cli::parse → dispatch；不含业务编排
  cli/
    mod.rs                 # clap 定义、全局参数、命令枚举
    filters.rs             # 筛选参数 → 配置的合并与校验
    output.rs              # 人类输出 / JSON 渲染 / 颜色
    exit.rs                # CliError → 退出码
  config/
    mod.rs                 # 配置读写入口
    model.rs               # config.json 结构、默认值、校验
    migrate.rs             # preferences.toml → config.json
  interactive/
    mod.rs                 # REPL、菜单栈、Action 分发
    prompt.rs              # Prompt trait（Select/Text/Confirm/MultiSelect 抽象）
    keys.rs                # Esc/Ctrl+C/Ctrl+D 语义与提示
    render.rs              # 主题、状态栏、等待行渲染
  ui/
    theme.rs               # ui 配置 → 渲染令牌（默认主题）
  io/
    log.rs                 # 日志级别、脱敏、--log-file
  service/
    mod.rs                 # 登录、取列表、候选、提交、监控的共享实现
    login.rs
    query.rs
    book.rs                # 复用 batch::run_batch
    watch.rs
    doctor.rs
  ...（auth.rs / api.rs / batch.rs / domain.rs / ocr.rs / config.rs / storage.rs 基本不动）
```

关键点：

- `main.rs` 变薄，只做参数解析和分发；现有菜单逻辑迁移到 `interactive/`。
- 交互模式与参数化模式共用 `service/`，避免两套提交逻辑（安全语义只有一份）。
- `batch.rs` 不动；`book` 与交互预约都调用 `run_batch`。

### 7.2 `Esc` 返回的实现

- 引入 `enum Action { Next(T), Back, Quit, Abort }`。
- `Prompt` trait 把 `inquire` 的 `InquireError` 映射为 `Action`：
  - `OperationCanceled`（`Esc`）→ `Back`
  - `OperationInterrupted`（`Ctrl+C`）→ `Back`（清空缓冲）
  - 其他错误 → 业务错误
- 菜单用 `Vec<MenuLevel>` 栈实现：`Back` 弹栈，根层 `Back` 打印提示。
- 单测不需要 TTY：用 `FakePrompt` 注入脚本化按键序列，断言层级与最终动作（这是交互层可测试的关键）。
- 注意 `inquire` 的 `Confirm` 默认按钮、`MultiSelect` 的默认勾选行为要保留现有语义；`Esc` 在确认页不能被解释为“默认值提交”。

### 7.3 业务层复用

从现有 `main.rs` 抽出：

- `service::login`：凭据读取（DPAPI/交互/stdin）、`SchoolClient` 构造、会话失效重登（一次）。
- `service::snapshot`：`lectures()` + `bookings()`（带一次重认证）。
- `service::candidates`：`filter_lectures` / `selected_conflicts` 的封装。
- `service::submit`：`run_batch` + 报告渲染。
- `service::watch`：轮询循环与状态变化检测。

`main.rs` 目前直接调用的 `authenticated_read`、`LiveBackend` 等迁入 `service/`。

### 7.4 依赖决策

| 依赖 | 用途 | 建议 | 理由 |
| --- | --- | --- | --- |
| `clap` 4（derive） | 子命令、参数、帮助、补全 | **引入** | 手写解析在本项目参数规模下会重复造轮子；clap 帮助输出、错误信息、`--` 处理成熟；MIT/Apache-2.0 与 GPL-3.0 兼容 |
| `rustyline` | 交互命令行历史/补全/`Ctrl+R` | **M2 引入** | Claude Code 式体验需要行编辑；`inquire` 只负责选择/确认，二者按阶段切换使用不冲突 |
| `clap_complete` | shell 补全脚本 | M4 可选 | 收益明确但不阻塞核心 |
| `assert_cmd` + `predicates` | CLI 黑盒测试（`--help`、非法参数、非 TTY 错误） | **dev-dependency** | 与现有 `ScriptedBackend` 集成测试互补 |
| `ctrlc` | 写阶段信号处理 | **M3 引入** | 跨平台、只置标志，不打断请求 |

约束：新增依赖会改动 `Cargo.lock`；按 AGENTS §3 跑全量检查并说明理由，`--locked` 构建保持可用。若评审不接受 `rustyline`，M2 可先做“菜单 + Esc 返回”，历史/补全顺延。

### 7.5 配置、数据与迁移

- 新配置文件 `<data>/config.json` 成为唯一事实源；`preferences.toml` 只在首次启动或 `config migrate` 时读取，迁移后备份为 `preferences.toml.bak`。
- 迁移规则：字段按 §5.6.1 映射；无法识别的旧字段保留在备份中并提示；迁移失败不覆盖旧文件，程序 fail-closed 并给 `doctor` 建议。
- `--config <FILE>` 支持参数 profile（例如 CI 用 `ci.json`）；文件路径本身不写入配置。
- 配置写入：临时文件 + 原子替换 + `.bak`；权限收紧（Linux 建议 `0600`，Windows 使用用户目录 ACL）。
- 凭据/会话文件与 DPAPI 行为不变；`logout` 只删会话，`logout --all` 才删凭据。
- 历史文件：`<data>/history`；`--no-history` 关闭；不记录凭据与 `--credentials-stdin` 内容。
- `ui` 主题配置随 `config.json` 落盘；用户设计稿对应的默认主题名写入 `ui.theme`。

### 7.6 版本与发布

- 建议版本 `2.0.0`：交互语义（`Esc` 不再退出）、退出码、输出契约都有变化；参数化命令本身是新增。
- README/CHANGELOG 需要写迁移说明：脚本不要再依赖“取消返回 0”；无参数行为仍是交互模式。
- `examples/check_connection` 保留一个版本，文档标注“已由 `doctor --network` / `list --json` 取代”。

## 8. 测试与验收

### 8.1 自动化测试

| 层 | 用例 |
| --- | --- |
| CLI 解析 | 各子命令参数、互斥（`--dry-run` vs `--yes`）、非法值（buffer、captcha retries、`--until`）、优先级合并 |
| 配置 | `config.json` 解析/默认值/未知字段保留；旧 `preferences.toml` 迁移（含 `--dry-run` 与失败恢复）；`config set/unset` 校验；`--save` 白名单；`--config` profile；优先级覆盖 |
| `Prompt` 抽象 | `Esc` → `Back`、`Ctrl+C` → `Back`、`Ctrl+D` → `Quit`、根层 `Esc` 不退出、确认页 `Esc` 不提交 |
| 服务层 | 复用 `ScriptedBackend`：`book --dry-run` 不调用 submit；取消/失败/待核实的报告与退出码 |
| 展示 | `ui` 主题解析、`--no-color` / `NO_COLOR`、80 列降级、符号回退（纯函数测试，不依赖 TTY） |
| 日志 | 级别过滤、脱敏（不出现密码/Cookie/验证码）、`--log-file` 大小上限与关闭 |
| 输出 | JSON serde 快照；人类输出关键行；`--json` 时 stdout 无杂讯 |
| 黑盒 CLI | `--help`、`--version`、未知命令、非 TTY 交互报错、`config set` 校验失败 |
| 回归 | 现有 33 项测试全绿；`batch.rs` 无改动 |

测试不联网；涉及真实学校的命令只在手工验收执行。

### 8.2 手工验收清单（Windows / Linux 各一遍）

- [ ] 无参数启动进入交互模式；`/help`、`?` 可发现命令。
- [ ] 每一层 `Esc` 都能返回上一级；根层 `Esc` 不退出。
- [ ] `Ctrl+C` 清空输入并回当前层级入口；根层连按两次退出。
- [ ] `/quit`、`exit`、`Ctrl+D` 正常退出（退出码 `0`）。
- [ ] 命令历史可上下翻；`Tab` 补全可用；历史文件不含凭据。
- [ ] `--help`、`help book`、`book --help` 内容完整且示例可复制。
- [ ] 非 TTY 下无参数运行给出明确错误与替代命令。
- [ ] `book --dry-run` 不发送写请求；`book --yes` 在测试账号上验证核验与“待核实即停止”。
- [ ] 首次启动自动迁移旧 `preferences.toml`，生成 `config.json` 与 `.bak`；`config migrate --dry-run` 不改文件。
- [ ] `--save` 只回写白名单键；`--yes`/`--json`/凭据不落盘；`--config` profile 可复用。
- [ ] `-q` 时无多余日志；`-v` 细节脱敏；`--log-file` 有上限且默认关闭。
- [ ] 用户设计稿对应的主题（符号/颜色/状态栏）通过 `ui` 配置生效，逻辑不变。
- [ ] `watch` / `book --wait-open` 到点反馈、`Esc` 停止、超时退出、不并发。
- [ ] `login --credentials-stdin` 不写会话文件（Windows 检查文件未生成）。
- [ ] 颜色关闭/`NO_COLOR`、conhost 与 Windows Terminal 显示正常。

### 8.3 CI

- 保持现有 Windows + Ubuntu 的 `fmt` / `clippy -D warnings` / `test` / `build --release --locked`。
- 新增：CLI 解析与黑盒测试随 `cargo test --all-targets` 跑；无需新增 CI 任务。
- 交互层不做真实 TTY 测试；依靠 `Prompt` 抽象单测 + 手工清单。

## 9. 文档同步

| 文档 | 更新内容 |
| --- | --- |
| `README.md` | 两种入口、示例命令、版本号、平台验证范围；旧配置迁移说明 |
| `docs/USER_GUIDE.md` | `Esc` 返回/取消语义、状态栏、等待与中断、日志级别、`config.json` 与迁移 |
| `docs/CLI_USAGE.md` | 改造成“参数参考 + 示例”：flags → JSON 键映射、`--save`/`--config`、JSON/退出码 |
| `docs/DEVELOPMENT.md` | 模块划分、依赖变更、配置模型与迁移、CLI/交互测试方法 |
| `AGENTS.md` | §0/§4/§6/§10：新命令、`--yes` 风险、配置迁移、日志脱敏、无 TTY 行为 |
| `docs/HTTP_PROTOCOL.md` | 预期不变（本次不新增接口） |
| `CHANGELOG` | 2.0.0 行为变化：`Esc` 语义、退出码、JSON 配置迁移 |

## 10. 里程碑

| 阶段 | 内容 | 完成标准 |
| --- | --- | --- |
| **M1** | `clap` 骨架；`--help`/`--version`；**JSON 配置（`config.json`）与旧 TOML 自动迁移**；`config show/get/set/unset/edit/init/migrate`；`--save`/`--config`；`login --check`；`list [--json]`；退出码定义；无参数保持现有交互 | 全量检查绿；迁移测试通过；CLI 帮助可用；JSON 快照测试通过 |
| **M2** | 交互层重构：菜单栈、`Esc` 返回、`Ctrl+C`/`Ctrl+D`、斜杠命令、状态栏、历史/补全；**用户设计稿 → `ui` 主题与渲染层** | 手工验收清单前 6 项通过；`Prompt` 单测覆盖；主题切换不改逻辑 |
| **M3** | `watch` / `book --wait-open` / `--dry-run` / `--yes` / `--json` 报告 / 写阶段信号处理；`-q`/`-v`/`--log-file` | 手工验收第 7–9 项通过；`batch.rs` 回归测试不变 |
| **M4** | `doctor`、`ocr test`、completions、颜色与打磨；版本 2.0.0、文档全量同步（含迁移说明） | §8.2 全部通过；README/USER_GUIDE/CLI_USAGE 与实现一致 |

## 11. 风险与缓解

| 风险 | 影响 | 缓解 |
| --- | --- | --- |
| 交互重构改变提交路径 | 削弱安全语义 | `batch.rs` 不动；`service::submit` 只有一处；回归测试 + 手工验收 |
| `inquire` 的 `Esc`/`Ctrl+C` 在 Windows Terminal / conhost 行为不同 | `Esc` 返回失效 | `Prompt` 层统一映射 + 两终端手工验收 |
| 新增依赖（clap/rustyline） | 依赖面、编译时间、许可 | 锁定版本；§7.4 说明理由；许可检查；必要时分阶段引入 |
| `--yes` 被误用 | 无意提交 | 默认确认；`--yes` 仅在参数化模式；文档醒目标注；`--dry-run` 先行 |
| 长等待期间会话失效 | 等待中断 | 复用一次重认证；失败给 `3` 并提示重新登录 |
| JSON 契约漂移 | 下游脚本破坏 | 约定只在主版本内新增字段；快照测试 |
| 历史记录泄露 | 隐私 | 不记录凭据；`--no-history`；文件权限收紧 |
| 配置迁移丢失/损坏字段 | 用户配置丢失 | 迁移前备份；`config migrate --dry-run`；未知字段保留；解析失败 fail-closed 不覆盖旧文件 |
| `--save` 把危险参数持久化 | 下次运行行为意外 | 白名单写入；`--yes`/`--json` 永不落盘；保存前展示差异 |
| 设计稿与终端能力冲突（emoji/宽字符/颜色） | 显示错乱 | 主题令牌可回退 ASCII；`NO_COLOR`；80 列与 conhost 验收 |
| 日志文件泄露 | 隐私 | 脱敏白名单单测；默认不落盘；权限收紧 |
| 轮询过于频繁 | 学校侧压力 | 间隔下限 5s、默认超时 30m、单请求顺序 |

## 12. 开放问题（需要拍板）

1. **配置格式**：以 `config.json` 为唯一事实源、旧 `preferences.toml` 首次启动自动迁移（建议），还是长期保留两份？
2. **`--save` 范围**：回写 `filter/network/booking/ocr/output/ui`，不写 `--yes`/`--json`/凭据——这个白名单够吗？
3. **参数 profile**：`--config book-night.json` 这种用法现在就要，还是先只做默认 JSON？
4. **日志默认**：默认 `normal`（建议，一行关键状态）还是直接 `quiet`？
5. **展示设计**：由你出设计稿（ASCII 草图/截图/描述均可），我先搭默认主题 + 可配置令牌（`ui`）。需要我先提供一版可改的 ASCII 模板吗？
6. **交互形态**：保留“菜单为主 + `/` 命令”（建议），还是纯 REPL 命令提示符？
7. **根层 `Esc`**：建议只提示“已在主菜单”，不退出；退出交给 `/quit`/`Ctrl+D`/两次 `Ctrl+C`。是否认可？
8. **`--yes` 非交互提交**：建议允许（单批顺序、强制核验、不确定即停），还是明确禁止非交互写操作？
9. **依赖**：接受引入 `clap` + `rustyline` +（dev）`assert_cmd` +（M3）`ctrlc` 吗？
10. **版本号**：建议 `2.0.0`；如果希望保守，可先出 `1.1.0` 只加参数、交互改造之后再升。
11. **帮助语言**：建议命令/参数名英文、说明中文（与现有文档风格一致），是否同意？
12. **轮询默认值**：间隔 5 秒、超时 30 分钟，是否合适？
13. **`examples/check_connection`**：建议保留一个版本后删除，由 `list --json` / `doctor --network` 取代。

## 附录 A：目标版本命令速查

```text
seu-lecture-reserve                         # 交互模式
seu-lecture-reserve login [--credentials-stdin] [--force] [--check]
seu-lecture-reserve logout [--all]
seu-lecture-reserve list [筛选参数] [--all|--candidates] [--json] [--save]
seu-lecture-reserve watch [筛选参数] [--interval 5s] [--until 19:00] [--timeout 30m] [--exit-on-open] [--json] [--save]
seu-lecture-reserve book (--id ID | --title TEXT...) [筛选参数]
                          [--ocr-model PATH --ocr-charset PATH --ocr-runtime PATH]
                          [--wait-open] [--wait-timeout 30m] [--poll-interval 5s]
                          [--captcha-retries 0-3] [--dry-run | --yes] [--json] [--save]
seu-lecture-reserve config path|show|get|set|unset|edit|init|reset|migrate ...
seu-lecture-reserve ocr check|test|path ...
seu-lecture-reserve doctor [--network] [--json]
seu-lecture-reserve help [COMMAND]
seu-lecture-reserve version

全局选项：[-d DIR] [-c FILE] [--json] [--no-color] [-q] [-v...] [--log-file PATH] [--no-status] [--no-input]
```

## 附录 B：示例会话

```text
$ seu-lecture-reserve
东南大学讲座预约 · 交互模式        /help 查看命令

  主菜单
  ❯ 查询并选择讲座预约
    只读查询讲座
    ...

  [未登录] [代理:关] [OCR:未配置]        Esc 返回 · Ctrl+C 取消 · ? 帮助

seu ▸ /login
? 一卡通号： 2026xxxx
? 统一认证密码： ********
✓ 登录成功（会话已加密保存）

seu ▸ /list --candidates
  1. 【线上】示例讲座 | 10-27 18:30–20:30 | 未开放（0/150）
  ...

seu ▸ /book --title "【线上】示例讲座" --wait-open
  等待开放：18:59:05 未开放（0/150）   刷新间隔 5s
  19:00:03 可预约（0/150）→ 继续
? 开始预约选中的 1 场讲座？ (y/N) y
  [成功] 【线上】示例讲座 — verified in bookings
```

参数化示例：

```powershell
seu-lecture-reserve list --json
seu-lecture-reserve book --title "【线上】示例讲座" --dry-run
seu-lecture-reserve book --title "【线上】示例讲座" --wait-open --yes --json

# 配置持久化：JSON 单一事实源
seu-lecture-reserve config init
seu-lecture-reserve config set filter.buffer_minutes 15
seu-lecture-reserve config set filter.titles --clear --push "【线上】示例讲座"
seu-lecture-reserve config show --json
seu-lecture-reserve list --candidates --save        # 把本次筛选回写到 config.json

# 参数 profile：一套文件一套参数
seu-lecture-reserve -c book-night.json book --title "【线上】示例讲座" --wait-open --yes

# 日志可省略/可展开
seu-lecture-reserve watch --title "【线上】示例讲座" -q     # 只留结果
seu-lecture-reserve list -vv --log-file .\seu.log          # 详细日志落盘

seu-lecture-reserve ocr test --image captcha.png
seu-lecture-reserve doctor --network
```

## 附录 C：行为对照（1.0.0 → 2.0.0）

| 场景 | 1.0.0 | 2.0.0 |
| --- | --- | --- |
| 无参数启动 | 进菜单 | 进交互模式（菜单 + 斜杠命令） |
| `--help` / `--version` | 被忽略，照常进菜单 | 正常输出帮助/版本 |
| 提示中按 `Esc` | 取消并退出（返回码 0） | 返回上一级；根层提示；退出需 `/quit`/`Ctrl+D` |
| 查询/预约完成 | 程序退出 | 交互模式回主菜单；子命令模式退出 |
| 无 TTY 运行 | `操作未完成：...` 返回码 1 | 明确说明并给出子命令建议 |
| 配置格式 | 单一 `preferences.toml` | `config.json`（JSON 单一事实源）+ 旧 TOML 自动迁移 |
| 配置修改 | 只能走菜单 | 菜单 + `config set/edit` + `--save` + `--config` profile |
| 日志/输出 | 步骤全打印，无法关闭 | `-q` 省略、`-v` 展开、`--log-file` 落盘、`--json` 分离 |
| 界面样式 | 硬编码在 `main.rs` | `ui` 主题配置 + 用户设计稿，逻辑不变 |
| 未开放等待 | 直接退出 | `watch` / `book --wait-open`，有状态反馈 |
| 取消退出码 | `0` | `2` |
