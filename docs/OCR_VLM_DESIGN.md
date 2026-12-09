# 设计稿：VLM 验证码识别（OpenAI 兼容接口）

状态：**已按简化方案实施**（2026-12-09），用户说明见 [OCR 配置速查 §7](OCR_SETUP.md#7-改用-vlm-接口识别可选)。下文为原始草案，与实施有以下差异（以实施为准）：

- 按用户要求跳过 §10 的离线评估，直接实现。
- VLM 设置全部来自环境变量与 `.env`（`OPENAI_API_KEY`、`OPENAI_BASE_URL`、`SEU_VLM_MODEL`、`SEU_VLM_REASONING_EFFORT`、`SEU_VLM_TIMEOUT`、`SEU_VLM_MAX_TOKENS`），`config.json` 只有 `ocr.engine`；没有 `ocr key` 子命令和 DPAPI 存储。读取顺序：进程环境变量 > 当前目录 `.env` > 数据目录 `.env`；程序只读不写。
- 新增推理强度设置，原样作为 `reasoning_effort` 发送；不发送 `temperature` 和 `detail`；`max_tokens` 仅在设置时发送。
- 暂未实现 `fallback_onnx`、401/403 立即停止本场；接口错误一律按一次失败尝试计，并原样显示接口返回的错误（密钥打码、最长 1000 字），不再自行解释状态码。
- 设置项只做最基本的检查（地址可解析且为 http/https、超时为正整数、`max_tokens` 为整数），推理强度等取值原样发送，由服务端判断。
- 代码位于 `src/vlm.rs`（设置、`.env` 解析、请求构造、回复解析、HTTP 客户端）与 `src/ocr.rs` 的 `Recognizer` 枚举。

## 1. 背景与目标

当前验证码只用本地 ONNX（ddddocr `common_old.onnx`）识别。2026-12-09 在 1023 张学校验证码上离线对比：ddddocr 有 97.1% 输出合格 4 位数字，PP-OCRv6 medium 只有 77.5%，并且人工抽查的不一致样本中 ddddocr 更准。通用 OCR 不如专用验证码模型；视觉大模型（VLM）是否更好，尚待实测。

目标：增加一个**可选**的识别引擎，通过 OpenAI 兼容的 Chat Completions 接口把验证码图片发给 VLM，取回 4 位数字。

非目标：

- 不取代本地 ONNX，也不改变默认行为；不配置就完全不联网。
- 不引入任何新的写请求路径：VLM 只替换"图片 → 4 位数字"这一步，提交仍经 `cli/submit.rs::submit`。
- 不支持流式、函数调用、多轮对话，也不做按服务商的特殊适配。

## 2. 安全不变量（沿用 AGENTS.md §5，不得削弱）

1. 结果只接受**正好 4 位 ASCII 数字**：回复去掉首尾空白后必须完全匹配 `^[0-9]{4}$`。不从长文本中抽取数字，不补零、不纠正、不替换。不合格按 `CaptchaRejected` 计。
2. 每场验证码尝试次数仍受 `booking.captcha_retries` 限制（默认 2，即最多 3 次）。接口超时或报错都算一次失败尝试，不额外重试。
3. 成功仍以预约记录核验为准。
4. API Key **不写入 `config.json`**，也不出现在命令行参数、日志或错误信息中。
5. 发往 VLM 的只有验证码图片和固定提示词，不带学号、Cookie 或讲座信息。
6. 测试不访问网络：请求构造与响应解析写成纯函数单测，HTTP 传输层可注入。

## 3. 配置

`config.json` 新增（均为非敏感项）：

| 键 | 默认 | 说明 |
| --- | --- | --- |
| `ocr.engine` | `"onnx"` | `onnx` 或 `vlm` |
| `ocr.vlm.base_url` | `""` | 例如 `https://api.openai.com/v1`；程序拼接 `/chat/completions`。只允许 `https://`，或 `http://` 加 `localhost`/`127.0.0.1`（本地模型服务） |
| `ocr.vlm.model` | `""` | 模型名，例如支持图片输入的视觉模型 |
| `ocr.vlm.timeout_seconds` | `8` | 单次请求超时，范围 2–20。超时按一次失败尝试计 |
| `ocr.vlm.detail` | `"low"` | `image_url.detail`，取值 `auto`/`low`/`high`；验证码很小，`low` 已足够且更省 |
| `ocr.vlm.max_tokens` | `8` | 回复长度上限；字段名可配置见 §6 |
| `ocr.vlm.fallback_onnx` | `false` | VLM 请求失败（超时、HTTP 错误、回复不合格）时，是否对**同一张图**再用本地 ONNX 识别一次。需同时配置好 `ocr.model` 等三个路径 |
| `ocr.vlm.system_proxy` | 跟随 `network.system_proxy` | 是否走系统代理 |

`ocr.engine=vlm` 时，`ocr.model/charset/runtime` 只在 `fallback_onnx=true` 时需要。

单次覆盖：`book --ocr-engine vlm|onnx`（不保存），与现有 `--ocr-*` 参数一致。

## 4. API Key

读取顺序（找到即停）：

1. 环境变量 `SEU_VLM_API_KEY`（全平台；适合 CI、脚本或非 Windows）。
2. Windows：DPAPI 加密文件 `<数据目录>\vlm_key.dpapi`，复用 `storage::save_secret/load_secret`。
3. 交互终端：提示输入，本次运行只放在内存中；Windows 上可选择保存为 DPAPI。

非 Windows **只有** 1、3 两种来源，不落盘（与凭据规则一致，禁止明文回退）。

新增命令：

```text
seu-lecture-reserve ocr key set      # 终端隐藏输入（或 --stdin 从标准输入读取），Windows 存 DPAPI
seu-lecture-reserve ocr key clear    # 删除 vlm_key.dpapi
seu-lecture-reserve ocr key status   # 只显示来源：环境变量 / DPAPI / 未设置，绝不显示 Key 内容
```

本地模型服务（如 Ollama、vLLM 的 OpenAI 兼容端点）不需要 Key 时，允许 Key 为空，此时不发送 `Authorization` 头。

## 5. 请求与响应

请求（`POST {base_url}/chat/completions`）：

```json
{
  "model": "<ocr.vlm.model>",
  "temperature": 0,
  "max_tokens": 8,
  "messages": [
    {"role": "system", "content": "You read CAPTCHA images. Reply with exactly the 4 digits shown, nothing else."},
    {"role": "user", "content": [
      {"type": "text", "text": "Digits:"},
      {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,<图片>", "detail": "low"}}
    ]}
  ]
}
```

- MIME 按图片头判定（JPEG/PNG），图片大小沿用现有 8 MiB 上限。
- 请求头：`Authorization: Bearer <key>`（Key 为空时省略）、`Content-Type: application/json`。
- 使用独立的 `reqwest` 客户端，**不共享学校会话的 Cookie 存储**；禁止跟随重定向到其他主机。

响应处理：

- 只读取 `choices[0].message.content`（字符串）；缺字段、`refusal` 非空或 `finish_reason` 不是 `stop`/`length` 都视为失败。
- 内容去掉首尾空白后按 §2.1 校验。
- HTTP 401/403：配置错误。本场立即停止，并提示检查 Key（不打印响应体）；避免用错误的 Key 耗尽重试次数。
- HTTP 429/5xx/超时：按一次失败尝试计，再按 `fallback_onnx` 决定是否当场用本地模型补救。
- 错误信息只报状态码和 `base_url` 的主机名；响应体最多记录 200 字节，并经 `cli::log::redact` 脱敏，且只在 `-vv` 下输出。

## 6. 兼容性开关

各家"OpenAI 兼容"接口有差异，预留两个配置项，默认值适配多数服务：

| 键 | 默认 | 用途 |
| --- | --- | --- |
| `ocr.vlm.token_field` | `"max_tokens"` | 部分新模型只接受 `max_completion_tokens` |
| `ocr.vlm.send_temperature` | `true` | 部分推理模型不接受 `temperature` |

不做更多适配；需要时用户自行选择支持标准字段的模型或网关。

## 7. 代码结构

```text
src/ocr.rs → src/ocr/mod.rs   trait Recognizer { fn recognize(&mut self, image: &[u8]) -> Result<String>; }
                    公共的 validate_prediction；enum Engine { Onnx(Ocr), Vlm { vlm: VlmOcr, fallback: Option<Ocr> } }
src/ocr/onnx.rs     现有 ONNX 实现原样迁入
src/ocr/vlm.rs      新增：VlmConfig、build_request()、parse_response()、VlmOcr
src/cli/submit.rs   LiveBackend 持有 Box<dyn Recognizer>，调用方式不变
src/cli/book.rs、interactive.rs   按 ocr.engine 构造引擎
src/cli/diag.rs     ocr check / ocr test / doctor 支持 vlm
src/config.rs       新增键、校验与 get/set
```

- `build_request` 与 `parse_response` 是纯函数，覆盖：data URL、`detail`、两种 token 字段名、无 Key 时不带头、各类不合格回复（`"1234."`、`"答案是1234"`、`" 0123\n"` 合格、`"１２３４"`、空、refusal）。
- HTTP 传输写成 `trait Transport`，测试用假实现，不开端口、不联网。
- `submit.rs` 的识别失败分支保持不变；只多一个"401/403 → 本场 `Failed`"的映射。

## 8. 命令与界面

- `ocr check`：`vlm` 引擎下只检查配置是否完整、Key 来源是否存在，**不联网**；加 `--network` 才用内置的一张示例图实际请求一次。
- `ocr test --image <图片>`：按当前引擎识别（`vlm` 会联网），输出原始回复和是否合格。
- 菜单 `配置 OCR 文件` 改名为 `配置验证码识别`：先选引擎，再填对应项。
- REPL 底栏：`[OCR:就绪]` 改为显示引擎，如 `[OCR:本地]`、`[OCR:VLM]`、`[OCR:VLM+本地]`。
- `doctor`：显示引擎、`base_url` 主机名、模型名、Key 来源和超时；`--network` 时测一次延迟。
- 每次预约开始前提示一次：`验证码将发送到 <主机名> 识别。`

## 9. 风险

| 风险 | 处理 |
| --- | --- |
| 接口延迟导致验证码过期 | 默认 8 秒超时；超时按失败计并换新验证码。延迟需实测，`doctor --network` 输出参考值 |
| 第三方接收验证码图片 | 只发图片；首次启用和每次预约前明确提示目标主机 |
| Key 泄露 | 只来自环境变量、DPAPI 或终端输入；日志统一脱敏；`config show` 不含 Key |
| 模型输出格式漂移（加句号、解释） | 严格校验，宁可失败也不抽取；提示词要求只回数字 |
| 费用 | 每次识别一次请求；重试上限不变。文档提示自行查询所用服务的计费 |
| 抢开放时刻的速度 | VLM 往返通常远慢于本地 ONNX（毫秒级）；`--fast` 场景建议保留本地引擎或启用 `fallback_onnx` |

## 10. 实施前的验证（离线，不访问学校）

1. 在用户选定的服务和模型上，用离线脚本对同一批 1023 张验证码识别：统计合格率、与 ddddocr 的一致率、P50/P95 延迟和失败率。
2. 人工标注约 50 张，计算 ddddocr 与 VLM 各自的真实准确率。
3. 只有 VLM 准确率明显更高、P95 延迟可接受时才实施。

## 11. 里程碑

| 阶段 | 内容 |
| --- | --- |
| V0 | §10 离线评估，结论记入本文 |
| V1 | `Recognizer` 抽象 + `VlmOcr` + 配置与 Key 管理 + 单测；`ocr test`/`check` 支持 vlm |
| V2 | 接入 `book` 与菜单预约；`fallback_onnx`；底栏与 `doctor` |
| V3 | 文档：`OCR_SETUP.md` 新增 VLM 一节、`CLI_USAGE.md`、`USER_GUIDE.md`、`AGENTS.md` §5/§6 补充 VLM 条目 |

## 12. 待定问题

1. 先在哪个服务和模型上评估（OpenAI、国内兼容服务，还是本地 Ollama/vLLM）？
2. `fallback_onnx` 默认开还是关？本稿默认关，以免没配本地模型的用户误以为有兜底。
3. 回复校验是否允许去掉末尾句号？本稿不允许，保持与本地 OCR 同样严格。
