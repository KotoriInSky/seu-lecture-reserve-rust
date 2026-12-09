# 东南大学讲座预约 · Rust CLI

东南大学研究生讲座预约工具，支持筛选、多选、验证码识别和时间冲突检查。

版本 `2.0.2`，可自行编译，或从 [Releases](https://github.com/KotoriInSky/seu-lecture-reserve-rust/releases) 下载预编译版本（Windows / Linux / macOS，x64 与 ARM64；不含 OCR 模型和 ONNX Runtime，准备方法见 [OCR 配置速查](docs/OCR_SETUP.md)）。更新说明见 [CHANGELOG](CHANGELOG.md)。

## 编译

安装 [Rust stable](https://rustup.rs/)。Windows 另需 Visual Studio C++ Build Tools；Ubuntu 需要 `build-essential` 和 `ca-certificates`。

```sh
git clone https://github.com/KotoriInSky/seu-lecture-reserve-rust.git
cd seu-lecture-reserve-rust
cargo build --release --locked
```

Windows 运行 `.\target\release\seu-lecture-reserve.exe`；Linux 运行 `./target/release/seu-lecture-reserve`。

## 使用

启动后在 `seu ▸` 提示符下回车打开菜单，或输入 `/help` 查看 `/list`、`/book` 等命令；`Esc` 返回上一级，`/quit` 退出。

1. 选择 `只读查询讲座`，输入一卡通号和统一认证密码。
2. 按 [OCR 配置速查](docs/OCR_SETUP.md) 准备模型、字符表和运行库，在 `配置验证码识别` 中填写路径。
3. 在 `指定讲座完整名称` 里填好要抢的讲座，选择 `查询并选择讲座预约`。尚未开放时会按开放时间等待（开放前 30 分钟内启动），底部显示倒计时；一旦有余票直接提交，不再二次确认。未指定名称时从列表里勾选。

程序核验预约结果后回到菜单。当前不提供定时、候补或并发预约。OCR 文件需另行准备，程序运行无需 Python、浏览器或显卡。

也可以不进菜单，直接用子命令：

```sh
seu-lecture-reserve --help
seu-lecture-reserve list --candidates
seu-lecture-reserve book --title "完整讲座标题" --wait-open --dry-run
seu-lecture-reserve config set filter.buffer_minutes 15
seu-lecture-reserve doctor --network      # 遇到网络或登录问题先自检
```

操作和筛选规则见 [使用指南](docs/USER_GUIDE.md)，逐屏菜单与子命令见 [CLI 使用说明](docs/CLI_USAGE.md)。

## 验证码识别：更换模型或改用 VLM

默认用本地 ddddocr 模型（`common_old.onnx`），离线、毫秒级，**推荐保持默认**。也可以：

- **换成其他 ONNX 模型**：须与 ddddocr 输入输出格式一致（灰度、高 64、CTC 字符表，空白项在第 0 位），例如用 [dddd_trainer](https://github.com/sml2h3/dddd_trainer) 自训的数字模型。见 [OCR 配置速查 §6](docs/OCR_SETUP.md#6-更换模型)。
- **改用视觉大模型（VLM）**：在 `.env` 中写 OpenAI 兼容接口的 `OPENAI_API_KEY`、`OPENAI_BASE_URL` 和模型名，再 `config set ocr.engine vlm`。见 [OCR 配置速查 §7](docs/OCR_SETUP.md#7-改用-vlm-接口识别可选)。

> **效果提示**：在学校验证码上实测（2026-12-09），换用通用模型都不如默认模型：
>
> | 识别方式 | 结果 |
> | --- | --- |
> | ddddocr（默认） | 1023 张中 97.1% 输出合格 4 位数字；3 张已知答案全对；毫秒级 |
> | PP-OCRv6 medium（通用 OCR） | 合格率仅 77.5%，常漏掉重复数字；未接入程序 |
> | deepseek-flash（VLM） | 3 张已知答案最多对 1 张；每次 1–13 秒 |
>
> 样本有限，但通用 OCR 和大模型对这类带干扰线的验证码明显更弱，VLM 还慢得多，开放时刻抢座时尤其吃亏。识别错误会消耗每场有限的验证码尝试次数（默认 3 次）。VLM 还会把验证码图片发给第三方并按次计费。更换前建议先用 `ocr test --image <图片>` 对几张验证码对比。

## 平台

| 平台 | 验证范围 |
| --- | --- |
| Windows x64 | 登录、OCR、预约及结果核验 |
| Linux x64（WSL2 Ubuntu） | 构建、OCR、登录和查询；测试使用 Windows 转发，直连及真实预约待验证 |

Windows ARM64、Linux ARM64 和 macOS 只提供 CI 编译产物，未做实际使用测试；非 Windows 平台账号与会话仅保存在内存中。详见 [Linux 与 WSL2](docs/LINUX.md)、[开发说明](docs/DEVELOPMENT.md)及[学校接口](docs/HTTP_PROTOCOL.md)。

## 许可与来源

源码采用 [GPL-3.0-only](LICENSE)。第三方依赖和模型适用各自的许可。

基于 [SEU_Lecture_Reserve](https://github.com/ApricityWang/SEU_Lecture_Reserve) 改写，OCR 使用 [ddddocr](https://github.com/sml2h3/ddddocr) 和 [ONNX Runtime](https://github.com/microsoft/onnxruntime)。
