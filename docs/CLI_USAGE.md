# CLI 使用说明

本文只讲**怎么操作**：从启动、选菜单，到看到预约结果。编译方法见 [README](../README.md#编译)，筛选规则、存储位置和网络问题见 [使用指南](USER_GUIDE.md)，OCR 文件准备见 [OCR 模型配置](OCR_MODEL.md)。

适用于 `seu-lecture-reserve` 2.0.1。不带参数启动进入**交互模式**（`seu ▸` 提示符 + 菜单 + `/` 命令）；带子命令（`login`、`logout`、`list`、`watch`、`book`、`config`、`ocr`、`doctor`、`completions`、`version`）走参数化模式，见 [第 11 节](#11-参数化子命令)。预约可在交互菜单中完成，也可用 `book` 子命令；目标确定后有余票即直接提交，不再二次确认（脚本等非交互运行需加 `--yes`，仅限单场）；不提供定时任务、候补或并发预约。

## 速查

| 我想…… | 怎么做 |
| --- | --- |
| 验证账号、网络、查看讲座 | 菜单选 `只读查询讲座`（不需要 OCR） |
| 配置预约用的验证码识别 | 先按 [OCR 配置](OCR_MODEL.md) 准备文件，再选 `配置验证码识别` |
| 改筛选条件、缓冲时间、代理 | 菜单选 `修改筛选与网络偏好` |
| 预约讲座 | 菜单选 `查询并选择讲座预约` |
| 换账号 | Windows 菜单选 `更换账号` |

整体流程：

```text
启动 → 主菜单 → 账号/登录 → 读取讲座列表
                       ├─ 只读查询：直接结束
                       └─ 预约：筛选 →（未指定名称时多选）→ 冲突检查 →（未开放则等待）→ 逐场提交 → 核验 → 结果报告
```

## 1. 启动

如果还没有编译，先按 [README](../README.md#编译) 安装 Rust 并执行 `cargo build --release --locked`。然后在仓库根目录执行（Windows PowerShell）：

```powershell
cargo run --release --locked
# 或者直接运行已编译的程序
.\target\release\seu-lecture-reserve.exe
```

Linux：

```bash
cargo run --release --locked
# 或者
./target/release/seu-lecture-reserve
```

`cargo run` 第一次会先编译；之后启动很快。编译好的程序可以在任意目录运行，偏好文件始终保存在用户数据目录（见第 7 节）。

启动后在底部显示输入框、快捷键和状态（仿 Claude Code）：

```text
东南大学讲座预约 · 交互模式        /help 查看命令
╭──────────────────────────────────────────────╮
│ > /li                                        │
╰──────────────────────────────────────────────╯
  › /list     只读列出讲座
    /login    登录统一认证（--check 只检查已保存会话）
  Tab 补全 · ↑↓ 选择 · 回车 执行 · Esc 收起        [已登录] [代理:关] [OCR:就绪]
```

- 输入 `/` 时输入框下方弹出命令列表（带说明）；`↑↓` 选择，`Tab` 补全，`回车` 直接执行高亮的命令，`Esc` 收起列表。输入命令和空格后，列表改为可用参数或配置键，底栏显示尚未使用的参数。
- 底栏左侧是当前可用的按键，右侧是登录、代理和 OCR 状态；终端太窄时状态另起一行。
- 输入框和底栏固定在窗口最底部，只有上方区域滚动（终端滚动区域）：命令输出、等待开放的状态、菜单都在上方显示，底部始终是输入框和状态。弹出列表变高时先把上方内容往上滚，不会遮住已有输出。
- 回车后在上方留下一行 `> 命令`，命令输出接在后面，底栏显示“执行中”；结束后输入框恢复可输入。退出（包括 Ctrl+C）时恢复整屏滚动。
- 光标始终在底部：菜单、多选、是/否确认、文本设置、一卡通号、密码和短信验证码都在底部面板里回答，问题显示在面板顶部，选项或输入框在下方，底栏显示按键。回答后上方留一行记录（如 `✔ 校区： 九龙湖校区`，密码显示为圆点）；命令输出时光标隐藏。
- 设置项都带输入样例：输入为空时框内显示灰色样例，底栏显示 `例：…`。例如讲座名称 `【线上】示例讲座；【线下】另一场讲座`、校区 `九龙湖校区；四牌楼校区；丁家桥校区`、缓冲 `0 或 15`、OCR 路径 `E:\ocr\common_old.onnx`。
- 终端宽度不足 40 列、不是终端、`TERM=dumb`，或设置了 `config set ui.prompt simple` 时，改用单行提示符 `seu ▸`（灰色行内提示，Ctrl+R 搜索历史）。

在提示符下直接**回车**（或输入 `/menu`）打开主菜单：

```text
? 主菜单
> 查询并选择讲座预约
  只读查询讲座
  修改筛选与网络偏好
  配置验证码识别
  更换账号              ← 仅 Windows 显示
```

也可以直接输入 `/` 命令，参数与子命令相同：

| 命令 | 作用 |
| --- | --- |
| `/book` | 不带参数：查询并选择讲座预约（同菜单第一项）；带参数同 `book` 子命令，如 `/book --title "…" --wait-open`。有余票直接提交 |
| `/watch [筛选参数]` | 只读监控状态变化（同 `watch` 子命令），`Ctrl+C` 停止并回到提示符 |
| `/list [筛选参数] [--candidates]` | 只读列出讲座 |
| `/login [--check]`、`/logout [--all]` | 登录（总是重新走统一认证；`--check` 只检查已保存会话）/ 清除会话 |
| `/config` | 不带参数：逐项编辑筛选与网络偏好；带参数同 `config` 子命令，如 `/config set filter.buffer_minutes 15` |
| `/ocr` | 配置验证码识别（本地 ONNX 路径或 VLM） |
| `/status`、`/help [命令]`、`/clear`、`/version` | 状态、帮助、清屏、版本 |
| `/quit`（或 `/exit`、`exit`） | 退出 |
| `/doctor [--network]`、`/ocr path\|check\|test --image <图片>` | 自检；OCR 检查与离线识别（`/ocr` 不带参数时配置路径） |

按键：

| 位置 | 按键 | 行为 |
| --- | --- | --- |
| 提示符 | `Tab` | 补全命令、参数名、`config` 子命令与配置键 |
| 提示符 | `↑` `↓` | 命令列表显示时选择，否则翻历史（保存在数据目录 `history`，`--no-history` 或 `SEU_NO_HISTORY=1` 关闭；只记录识别出的 `/` 命令；单行模式另有 `Ctrl+R` 搜索） |
| 提示符 | `←` `→` `Home` `End`、`Ctrl+A/E/U/K/W`、`Ctrl+L` | 移动光标、删到行首/行尾/前一个词、清屏 |
| 提示符 | `Esc` | 先收起命令列表，再按清空当前输入，不退出 |
| 提示符 | `Ctrl+C` | 有输入时清空；空行时第一次提示，连按两次退出 |
| 提示符 | `Ctrl+D` | 退出 |
| 菜单 / 输入 / 多选 | `Esc` 或 `Ctrl+C` | 返回上一级；编辑偏好中途返回会放弃本次全部改动；多选时返回不提交 |

- 单行模式下，提示符后有一行灰色操作提示：空行时显示快捷键；输入 `/li` 时补全出 `st  只读列出讲座`；输入 `/list ` 后列出尚未使用的参数。设置 `NO_COLOR` 或 `output.color=never` 时不着色。
- 每个操作完成后在提示符上方重新显示状态行（登录、代理、OCR），再回到 `seu ▸`；登录会话在本次运行中保持。命令出错只打印错误，不退出程序。
- 未知命令会给出相似建议（如 `/lst` → `/list`）。
- 交互模式需要真实终端；stdin/stdout 被重定向时报错退出（返回码 1）并给出可用的子命令；交互模式不接受 `--json`。

## 2. 菜单各项做什么

| 菜单项 | 作用 | 联网/写入 |
| --- | --- | --- |
| 查询并选择讲座预约 | 加载 OCR → 登录 → 列讲座 → 按筛选生成候选（指定名称时直接作为目标，否则多选）→ 未开放则等待 → 逐场提交预约 → 核验结果 | 登录、查询，**会直接提交预约** |
| 只读查询讲座 | 登录 → 列出全部讲座及状态、已有预约数量，然后结束 | 只读，不提交 |
| 修改筛选与网络偏好 | 编辑筛选条件、缓冲时间、是否走系统代理 | 不联网 |
| 配置验证码识别 | 选本地 ONNX 或 VLM 接口；本地需填模型、字符表、ONNX Runtime 三个路径，VLM 读取 .env | 不联网 |
| 更换账号（仅 Windows） | 重新输入一卡通号和密码，保存新凭据并删除旧会话 | 不联网 |

每项完成后回到主菜单；在主菜单按 `Esc` 回到 `seu ▸` 提示符。

## 3. 第一次使用

### 第 1 步：只读查询，确认登录和网络

选择 `只读查询讲座`，按提示输入：

```text
一卡通号：
统一认证密码：          ← 不回显
```

第一次走到需要登录的菜单（`只读查询讲座` 或 `查询并选择讲座预约`）时才会询问账号；之后凭据用当前 Windows 用户的 DPAPI 加密保存在数据目录，后续启动不再询问。密码输错、换电脑或换 Windows 用户后需要重新输入，也可以用 `更换账号` 主动更换。

登录过程：

- 学校要求短信二次认证时，程序先请求发送短信，再提示 `学校已发送短信验证码，请输入：`（同样不回显）；发送失败会报 `短信验证码发送失败，请稍后重试`。
- 学校要求登录图形验证码时，程序会报 `学校要求登录图形验证码；当前尚未验证该认证分支，请稍后再试` 并停止。这个分支没有实现，换时间重试或先用学校网页登录。
- 入口被重定向到 VPN 门户时，会报 `未进入学校统一认证页，可能被代理或网络门户重定向`。先关闭程序内的系统代理选项，或检查当前网络。

登录成功后输出类似：

```text
正在验证登录会话并读取讲座……
当前 42 场讲座，3 条已有预约记录。
1. 【线下】示例讲座
   其他 | 10-15 13:30–15:30 | 九龙湖校区报告厅
   可预约（649/650）
2. 【线上】另一场讲座
   其他 | 10-16 19:00–20:30 | 腾讯会议
   未开放（0/300）
```

列表里的状态共有 `可预约`、`未开放`、`预约已结束`、`名额已满`、`已预约`、`已取消`，括号内是 `已预约人数/总名额`。这一步不需要 OCR，也不受筛选条件影响，列出的是全部讲座；看完回到菜单。

### 第 2 步：准备并配置 OCR（预约才需要）

只读查询不需要 OCR。要提交预约，需要三个本地文件，准备方法见 [OCR 模型配置](OCR_MODEL.md)：

1. `common_old.onnx` 模型。
2. 配套的 `ddddocr-charset.json` 字符表。
3. ONNX Runtime 动态库（Windows 为 `onnxruntime.dll`，Linux 为 `.so`），同目录保留配套的 providers 库。

然后选 `配置验证码识别`，依次填写三个完整路径：

```text
ddddocr common_old.onnx 文件：
配套 ddddocr 字符配置 JSON 文件：
ONNX Runtime 动态库（Windows .dll / Linux .so）：
```

可以直接把文件拖进终端（路径带引号也可以，程序会去掉首尾引号）。填写的文件必须真实存在，否则会报 `文件不存在：...` 并回到菜单（本次修改不保存）。移动模型或运行库后要回来重新配置。

### 第 3 步：设置筛选和网络

选择 `修改筛选与网络偏好`，按提示逐项填写：

| 提示 | 说明 |
| --- | --- |
| `指定讲座完整名称：` | 多个用英文 `;` 或中文 `；` 分隔；精确匹配完整标题。填了名称就忽略类别和校区条件 |
| `讲座类别：` / `校区：` | 精确匹配；留空表示不限 |
| `包括线上讲座？` / `包括线下讲座？` | 默认都包含；关掉对应项会排除该类型 |
| `场次间缓冲分钟数（0 表示首尾相接允许）：` | 两场活动之间至少留出的间隔，范围 0–1440 分钟 |
| `通过系统代理访问学校？通常选择否。` | 默认否；需要代理时才开，并且终端本身也要设置好代理环境变量 |

> 筛选会排除满员、未开放、预约已结束、已预约和与已有预约时间冲突的场次。精确匹配意味着标题要一字不差。完整规则见 [使用指南](USER_GUIDE.md#筛选)。

设置会自动保存，下次启动继续使用。

## 4. 预约的完整操作

1. 主菜单选 `查询并选择讲座预约`。
2. 沿用上次保存的筛选（要改先用 `修改筛选与网络偏好` 或 `/config`）。如果还没配置 OCR，先提示 `预约需要配置本地 OCR 模型。` 并当场填写三个路径；OCR 在登录前加载好。
3. 输入账号（Windows 已保存凭据时跳过），然后和只读查询一样登录、读取并打印讲座列表。
4. 程序按筛选条件生成候选场次。若设置了 `指定讲座完整名称` 且目标讲座还显示 `未开放`，程序会保持登录并按开放时间等待（规则见 [第 12 节](#12-监控与预约子命令)）。等待时终端底部有一行原地刷新的状态：`⏳ 18:59:05 未开放（0/150） · 距开放 54s · 已查询 12 次 · Ctrl+C 停止等待`；状态变化时另起一行打印。输出被重定向时改为每分钟一行。`Ctrl+C` 停止等待并回到菜单。其他没有候选的情况会输出 `当前没有符合筛选条件且可预约的讲座。` 并回到菜单。
5. 设置了 `指定讲座完整名称` 时，匹配到的场次就是本次目标，**不再弹出选择**，直接进入第 8 步；这些场次互相时间冲突时整批不提交并提示调整名称。未指定名称时进入多选：

   ```text
   ? 选择本次预约的讲座： ›          （底部提示：空格勾选 · Enter 继续 · Esc 返回上一级）
      [ ] 1 · 【线下】示例讲座 · 10-15 13:30
   ```

   方向键移动，`空格` 勾选/取消，`回车` 提交。**上次选中的场次会被预选**（保存的是选择动作，不代表已提交），提交前请确认勾选是否正确；本次一个都不选直接回车，会输出 `未选择讲座，返回主菜单。`；按 `Esc` 也会返回。
6. 如果勾选的场次互相时间冲突，程序打印 `以下所选讲座时间冲突，请重新选择：` 和冲突的标题对，并回到多选重新选，直到没有冲突为止。
7. （OCR 已在第 2 步加载。）
8. 不再二次确认：打印 `▶ 有余票，开始提交 N 场：<标题> · Ctrl+C 可在当前场次核验后停止` 后立即提交。
9. 逐场处理，每场打印 `正在处理：<标题>`。每场最多尝试 3 次验证码（首次 + 2 次重试）；识别结果不是 4 位数字时打印 `验证码未识别为四位数字，将在次数限制内刷新重试。`。整个过程串行，不会并发，也不会同时开多个会话。
10. 收到“成功”或“结果不确定”的响应后都会重新查询预约记录核验，最后输出报告：

    ```text
    本次预约结果：
    [成功] 【线下】示例讲座 — verified in bookings
    [失败] 【线上】另一场讲座 — captcha retry limit reached
    ```

## 5. 结果状态怎么读

| 状态 | 含义 | 建议 |
| --- | --- | --- |
| `[成功]` | 服务端返回成功，**且随后的预约记录快照里确实有这个讲座 ID**（`verified in bookings`） | 不需要重复预约 |
| `[失败]` | 学校明确拒绝（额度、状态变化等），或验证码尝试次数用完 | 可修正原因后重新运行；文案可能是学校返回的中文，也可能是程序的英文原因（见下表） |
| `[跳过]` | 提交前预检就没通过：已预约、与已有预约冲突、场次不可预约、重复选中，或前一场结果不明导致停止后续提交 | 按提示原因处理；结果不明时先查学校系统 |
| `[结果待核实]` | 请求发出后无法确认是否成功（服务端响应异常、核验失败等） | **立即到学校系统核对**；程序会停止后续提交，不要当成失败直接重试 |

几个重要语义：

- “成功”只以预约记录为准，服务端返回成功只是前提。
- 结果不确定时程序不会自动重试写请求，后续场次会被跳过；重新运行前先确认前一次到底有没有约上。
- 同一批次内最多自动重新认证一次；再失效就按失败处理。
- 程序不提供取消预约，取消要在学校系统里操作。

报告里常见的英文原因：

| 文案 | 含义 |
| --- | --- |
| `verified in bookings` | 成功；已在预约记录中核对到 |
| `already booked` | 跳过；这条预约本来就存在 |
| `conflicts with existing booking` | 跳过；与已有预约（含线上）时间冲突 |
| `lecture is not reservable` | 跳过；场次当前不可预约 |
| `captcha retry limit reached` | 失败；本场验证码尝试次数用完 |
| `booking state unknown after prior submission; refresh before continuing` | 跳过；前一场结果不明，后续提交已停止 |
| `stopped by user before submission` | 跳过；按了 `Ctrl+C`，这一场没有提交 |
| `verified in bookings on delayed recheck` | 成功；首次核验未找到，约 4 秒后复查预约记录时找到 |
| `... not present in verification snapshot; no automatic retry` | 待核实；提交后核验时没查到该 ID，也不会自动重试 |

## 6. 运行中取消与中断

- 在菜单或输入提示中按 `Esc` / `Ctrl+C`：返回上一级，不退出程序；多选时返回不会提交。
- 等待开放或 `watch` 时按 `Ctrl+C`：停止等待，不提交（交互模式回到菜单/提示符，子命令返回码 2）。
- 逐场提交时按 `Ctrl+C`：不打断进行中的请求，当前场次提交并核验后停止，剩余场次标为 `stopped by user before submission`（跳过）；再按只会提示稍候。
- 其他时候（如子命令读取列表中）按 `Ctrl+C` 直接退出，返回码 2。
- 不要在提交过程中强行关窗口：可能留下“已提交但没来得及核验”的状态。下次启动先跑一次 `只读查询讲座` 核对已有预约，再决定是否重新预约。
- 出错时程序向 stderr 打印 `错误：...`（可能附 `提示：...`），返回码见 [第 11 节](#11-参数化子命令)。非 0 返回码不代表预约一定失败，先读错误信息。

## 7. 数据与安全

| 平台 | 数据目录 | 保存内容 |
| --- | --- | --- |
| Windows | `%LOCALAPPDATA%\SEU\LectureReserve\data` | `config.json`、`credentials.dpapi`、`session.dpapi` |
| Linux | `~/.local/share/lecturereserve/`（`XDG_DATA_HOME` 可覆盖） | 仅 `config.json`；账号和会话只留在内存 |

数据目录可用 `-d/--data-dir` 或环境变量 `SEU_DATA_DIR` 覆盖。

- Windows 上凭据和登录会话都用当前 Windows 用户的 DPAPI 加密，不能在别的电脑或用户下解密；解密失败时程序提示重新输入。`更换账号` 会更新凭据并删除旧会话。
- 会话文件损坏时，程序会把它改名为 `session.invalid.dpapi` 再重新登录，这是预期行为。
- Linux 每次启动都要重新输入账号密码，程序不会写明文凭据或会话文件。
- `config.json` 是普通 JSON，可用 `config edit` 或 `config set` 修改；每次写入前校验，旧版本保留为 `config.json.bak`。不要在数据目录里放密码、Cookie 之类的明文文件。
- 旧版的 `preferences.toml` 会在首次启动时迁移为 `config.json`（终端中先询问，无终端时自动迁移），原文件备份为 `preferences.toml.bak`。拒绝迁移时本次只读使用旧文件，修改不会保存。
- `config.json` 无法解析时会改名为 `config.json.invalid` 并以默认值重建，可从 `.bak` 恢复。
- 凭据、Cookie、短信验证码不会出现在日志或错误信息里；排查问题时也不要贴出这些内容。

## 8. 只读连接检查（可选）

仓库里另有一个示例程序，只做**真实登录 + 只读查询**，不提交预约。仅在网络/登录排障时使用：

```powershell
cargo run --locked --example check_connection
```

Windows 默认复用主程序保存的 DPAPI 凭据；Linux 会提示输入账号和密码。如果学校要求短信二次认证，仍会在终端提示输入验证码。成功时输出讲座数量和已有预约数量。

如果不想交互输入，可以从标准输入传 JSON（会强制使用内存会话，不写会话文件）：

```powershell
'{"card_number":"你的卡号","password":"你的密码"}' | cargo run --locked --example check_connection -- --credentials-stdin
```

注意：

- 这是示例程序（`--example`）；主程序对应的是 `login --credentials-stdin`（见第 11 节）。
- 它仍然会真实访问学校系统并登录；不需要时不要运行。
- 该模式会把密码放进进程的标准输入，适合可信的本机管道，不要写进脚本参数或临时文件。

## 9. 常见问题

| 现象 | 处理 |
| --- | --- |
| OCR 相关英文报错（如 `Cannot initialize ONNX Runtime`、`Expected one OCR input named input1`） | OCR 三个路径失效或配置不匹配；重新选 `配置验证码识别`，保持 providers 库与主运行库同目录 |
| `文件不存在：...` | 路径写错；填完整绝对路径，或把文件拖进终端 |
| `当前没有符合筛选条件且可预约的讲座` | 检查开放时间、余量、筛选条件，以及是否与已有预约冲突 |
| 无法连接 / 跳转 VPN 门户 | 检查网络和系统代理；先尝试关闭程序内的代理选项，再设置终端代理环境变量 |
| `原凭据无法解密，请重新输入。` | 换了 Windows 用户或电脑，按提示重新输入；或选 `更换账号` |
| `检测到旧配置 ...，迁移为 config.json？` | 选是即可；旧文件会备份为 `preferences.toml.bak` |
| `保存的会话不可用，将重新登录：...` | 正常兜底，会自动重新登录；反复出现时检查网络或更换账号 |
| 验证码连续识别失败 | 该场达到 3 次尝试上限后放弃；可换时间重跑，或到学校网页手动预约 |
| 状态是 `[结果待核实]` | 先登录学校系统核对预约记录，确认没有约上再重试 |

## 10. 相关文档

- [README](../README.md) — 编译、平台验证范围、许可
- [使用指南](USER_GUIDE.md) — 筛选规则、预约冲突、保存数据与常见问题
- [OCR 模型配置](OCR_MODEL.md) — 模型、字符表和运行库的准备方法
- [Linux 与 WSL2](LINUX.md) — Linux 编译、OCR 运行库、WSL 网络
- [开发说明](DEVELOPMENT.md) — 测试、结构、真实接口检查
- [学校接口](HTTP_PROTOCOL.md) — 已核实的认证和预约接口

## 11. 参数化子命令

所有子命令都支持 `--help`。全局参数可写在子命令前后：

| 参数 | 说明 |
| --- | --- |
| `-d, --data-dir <DIR>` | 覆盖数据目录（`SEU_DATA_DIR`） |
| `-c, --config <FILE>` | 使用另一份 JSON 配置（profile，`SEU_CONFIG`）；不存在时按默认值，写入时创建 |
| `--json` | stdout 只输出一个 JSON 文档，提示走 stderr；隐含 `--no-input` |
| `-q, --quiet` | 只保留错误与最终结果 |
| `--no-input` | 禁止交互提示；需要输入时直接报错 |

```powershell
seu-lecture-reserve login                 # 总是重新走统一认证（用保存的凭据，或在终端输入）
seu-lecture-reserve login --check         # 只检查已保存会话（Windows），不输入凭据
'{"card_number":"…","password":"…"}' | seu-lecture-reserve login --credentials-stdin   # 仅内存会话，不写盘
seu-lecture-reserve logout [--all]        # 删除会话；--all 同时删除保存的凭据

seu-lecture-reserve list                  # 只读列出全部讲座
seu-lecture-reserve list --candidates --title "【线上】示例讲座"
seu-lecture-reserve list --candidates --campus 九龙湖校区 --buffer-minutes 15 --save
seu-lecture-reserve list --json

seu-lecture-reserve config path|show
seu-lecture-reserve config get filter.buffer_minutes
seu-lecture-reserve config set filter.buffer_minutes 15
seu-lecture-reserve config set filter.titles --clear --push "【线上】示例讲座"
seu-lecture-reserve config unset filter.buffer_minutes
seu-lecture-reserve config edit | init [--force] | reset (KEY | --all) | migrate [--dry-run]
```

`list`、`login`、`logout` 会访问学校系统或本地会话；`config` 只改本地文件。不提供 `--card-number`/`--password`，凭据只走终端输入或 `--credentials-stdin`。`login --credentials-stdin` 遇到短信二次认证需要终端，管道模式下会报错。

筛选参数与配置键：

| 参数 | 配置键 |
| --- | --- |
| `--title <TEXT>`（可重复） | `filter.titles` |
| `--category <TEXT>`（可重复） | `filter.categories` |
| `--campus <TEXT>`（可重复） | `filter.campuses` |
| `--online true\|false`、`--offline true\|false` | `filter.online`、`filter.offline` |
| `--buffer-minutes <0-1440>` | `filter.buffer_minutes` |
| `--proxy` / `--no-proxy` | `network.system_proxy` |

参数只影响本次运行；加 `--save` 才写回当前配置文件。其他键：`booking.captcha_retries`（0–3，默认 2）、`booking.wait_open`、`booking.wait_timeout_seconds`（≤1800）、`booking.poll_interval_seconds`（≥5）、`ocr.engine`（`onnx`/`vlm`，VLM 设置见 [OCR 配置速查](OCR_SETUP.md#7-改用-vlm-接口识别可选)）、`ocr.model`/`ocr.charset`/`ocr.runtime`、`output.color`、`output.verbosity`、`output.log_file`、`ui.*`。`version` 和 `last_selected_ids` 只读。`output.verbosity`（`quiet`/`normal`/`verbose`/`debug`）与 `output.log_file` 在未给 `-q`/`-v`/`--log-file` 时生效。

返回码：

| 码 | 含义 |
| --- | --- |
| `0` | 成功 |
| `1` | 参数、配置或内部错误 |
| `2` | 用户取消 |
| `3` | 登录失败或会话无效 |
| `4` | 网络或代理错误 |
| `5` | 无候选：`list --candidates` 为空；`watch` 没有匹配讲座；`book` 目标不在列表、未开放（未加 `--wait-open`）、已满/已结束/冲突，或等待超时 |
| `6` | `book` 存在结果待核实的场次（未自动重试，需人工核对） |
| `7` | `book` 存在失败场次（成功场次已核验） |

`--json` 下出错时，stderr 输出 `{"error":{"kind":…,"code":…,"message":…,"hint":…}}`，stdout 为空。`list --json` 的每场讲座包含 `status_code`（`open`/`not_open`/`closed`/`full`/`booked`/`cancelled`）、`status_text`、`seats`、`opens_at`、`closes_at`，时间为 RFC 3339。

## 12. 监控与预约子命令

### watch（只读）

```powershell
seu-lecture-reserve watch --title "【线上】示例讲座"                 # 每 5 秒刷新，最长 30 分钟
seu-lecture-reserve watch --campus 九龙湖校区 --interval 10s --until 19:05
seu-lecture-reserve watch --title "【线上】示例讲座" --exit-on-open --json
```

- 目标由筛选参数决定（不看是否可预约、是否冲突）；未给任何筛选时监控全部讲座。只在状态变化时打印一行。
- `--interval` 不小于 `5s`；`--until HH:MM` 与 `--timeout`（不超过 `30m`）二选一，默认 `booking.wait_timeout_seconds`。
- `--exit-on-open`：目标都离开“未开放”且至少一场可预约时结束。`--json` 在结束时输出目标状态、`end`（`opened`/`timeout`/`stopped`）与 `requests`（查询次数）。
- 到时限正常结束（返回码 0）；`Ctrl+C` 停止（返回码 2）。

### book（会写学校数据）

```powershell
seu-lecture-reserve book --title "【线上】示例讲座" --dry-run              # 只看计划，不提交
seu-lecture-reserve book --title "【线上】示例讲座" --wait-open           # 等开放，有余票直接提交
seu-lecture-reserve book --id <ID> --wait-open --yes                      # 无人值守，只允许单场
seu-lecture-reserve book --id <ID> --wait-open --yes --fast --json
```

- 目标：`--id`（来自 `list --json`）或完整标题 `--title`（可重复，仍受 `--online`/`--offline` 限制）。匹配到的场次就是本次目标，不弹选择（互相冲突时整批拒绝）；带 `--yes` 时必须只匹配一场。
- 流程：先加载 OCR → 登录并读取列表与已有预约 → 冲突检查 →（`--wait-open` 时）等待开放 → 逐场提交 → 以预约记录核验。在终端里运行时不再二次确认。
- 等待规则：等待使用学校返回的开放时间（`YYKSSJ`）和服务器时间（`xtdqsj`）校正本机钟差：距开放 10 分钟以上每 60 秒查一次，10–5 分钟每 15 秒，5–1 分钟每 5 秒，最后 60–10 秒每 1 秒，最后 10 秒到开放后 10 秒每 0.5 秒，开放后 10–60 秒每 1 秒；开放 60 秒后仍未开放即停止。查询始终单线程顺序进行，单次运行最多 500 次，等待窗口最长 30 分钟（开放时间更远时直接报错，请在开放前 30 分钟内启动）。按 `Ctrl+C` 停止等待。 学校未给出开放时间时，按 `--poll-interval`（不小于 `5s`，默认 `booking.poll_interval_seconds`）刷新。`--wait-timeout` 不超过 `30m`。
- `--dry-run`：只登录、读取和本地检查，打印将提交的场次（未开放的目标也列出），不调用预约检查、不取验证码、不提交。与 `--yes` 互斥。
- `--yes`：非交互运行（脚本、计划任务、`--json`、`--no-input`、stdin 不是终端）时必须给出，表示允许直接提交；没有它会直接报错，防止脚本误提交。仍逐场核验、结果不明即停止。
- `--fast`：必须与 `--yes` 同用。首次尝试跳过预约检查（`appiontCheck.do`）直接取验证码提交；若被学校拒绝且原因不是名额已满/已结束/已预约，则回退完整流程再试一次。结果不明或网络错误时立即停止，不重试写请求。
- `--captcha-retries 0–3`：验证码额外重试次数，默认 2（每场最多 3 次）。
- `--ocr-engine onnx|vlm`、`--ocr-model`/`--ocr-charset`/`--ocr-runtime` 只用于本次；`--save` 写回筛选、代理与 `booking.*`，不写 OCR 路径和 `--id`。
- 结束时输出每场结果和汇总：`完成：x 成功 / y 失败 / z 跳过 / w 待核实`。`--json` 输出 `{"results":[{id,title,status,status_text,reason}],"summary":{…}}`。
- 从快捷方式或双击单独打开的窗口里运行子命令时，程序结束前会等待回车，避免窗口立即关闭。

## 13. 自检、OCR、日志与补全

```powershell
seu-lecture-reserve doctor                 # 本地检查：数据目录、配置、DPAPI、凭据、会话、OCR、代理
seu-lecture-reserve doctor --network       # 另外访问学校入口一次（只读）并检查已保存会话是否有效
seu-lecture-reserve ocr path               # 三个 OCR 路径及是否存在
seu-lecture-reserve ocr check              # 加载模型、字符表和运行库（不联网）
seu-lecture-reserve ocr test --image captcha.png
seu-lecture-reserve list -v                # 显示步骤细节；-vv 显示每次查询耗时与时钟偏差
seu-lecture-reserve book --title "…" --wait-open --log-file .\seu.log
seu-lecture-reserve completions powershell | Out-String | Invoke-Expression
```

- `doctor` 每项显示 `✓`/`!`/`✗` 和下一步建议；有失败项时返回码 1（学校入口失败为 4）。`--json` 输出 `{"ok":…,"checks":[{name,level,detail,hint}]}`。`--network` 会报告入口是正常跳到统一认证，还是被重定向到其他域名（网络门户、VPN、代理）。
- `ocr test` 输出原始识别结果，并说明是否为提交时可用的四位数字；不会纠正或补零。
- `-v`/`-vv` 输出到 stderr，`--log-file` 追加写文件（超过 5 MB 时先改名为 `.1`）；两者都会遮盖密码、Cookie、验证码、ticket 等字段，也不记录凭据内容。
- `completions` 支持 `bash`、`zsh`、`fish`、`powershell`、`elvish`。

