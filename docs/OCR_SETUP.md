# OCR 配置速查

预约时程序要自动识别 4 位数字验证码，需要三个本地文件。Release 压缩包和源码仓库都**不含**这些文件，需按本文自行准备一次。只读查询（`list`、`只读查询讲座`）不需要 OCR。

模型格式、预处理和解码细节见 [OCR 模型配置](OCR_MODEL.md)；本文只讲怎么准备和填写。

## 1. 需要哪三个文件

| 配置键 | 文件 | 说明 |
| --- | --- | --- |
| `ocr.model` | `common_old.onnx` | ddddocr 1.6.1 默认模型，约 13.6 MB，各平台通用 |
| `ocr.charset` | `ddddocr-charset.json` | 字符表（默认模型为 8210 项）及预处理配置，各平台通用 |
| `ocr.runtime` | ONNX Runtime 动态库 | **必须与程序的系统和架构一致**，见下表 |

| 程序版本 | `ocr.runtime` 填写的文件 |
| --- | --- |
| Windows x64 | `onnxruntime.dll` |
| Linux x64 / ARM64 | `libonnxruntime.so` 或带版本号的 `libonnxruntime.so.1.x.y` |
| macOS | `libonnxruntime.dylib` 或带版本号的 `libonnxruntime.1.x.y.dylib` |

运行库目录里的其他文件（如 `onnxruntime_providers_shared.dll` / `libonnxruntime_providers_shared.so`）要留在同一目录，不要只拷走主库。

## 2. 准备文件

需要 Python 3.11 及以上（只在准备时用一次，程序运行不需要 Python）。在任意空目录执行。

**Windows（PowerShell）**

```powershell
python -m venv ocr-venv
.\ocr-venv\Scripts\python.exe -m pip install ddddocr==1.6.1 onnxruntime==1.31.0
```

**Linux / macOS**

```bash
python3 -m venv ocr-venv
ocr-venv/bin/python -m pip install ddddocr==1.6.1 onnxruntime==1.31.0
```

Ubuntu 提示缺少 venv 时先 `sudo apt install python3-venv`。

然后把下面的脚本保存为 `export_ocr.py`，用刚才环境里的 Python 运行（Windows：`.\ocr-venv\Scripts\python.exe export_ocr.py`；Linux/macOS：`ocr-venv/bin/python export_ocr.py`）：

```python
import json
import shutil
from pathlib import Path

import ddddocr
import onnxruntime

output = Path('ocr-files')
output.mkdir(exist_ok=True)
ocr = ddddocr.DdddOcr(show_ad=False)
charset = ocr.ocr_engine.get_charset()
assert len(charset) == 8210 and charset[0] == ''
config = dict(charset=charset, word=False, image=[-1, 64], channel=1)
(output / 'ddddocr-charset.json').write_text(
    json.dumps(config, ensure_ascii=False), encoding='utf-8')
shutil.copyfile(Path(ddddocr.__file__).parent / 'common_old.onnx',
                output / 'common_old.onnx')

capi = Path(onnxruntime.__file__).parent / 'capi'
print('模型与字符表:', output.resolve())
print('运行库目录:  ', capi.resolve())
for f in sorted(capi.iterdir()):
    if 'onnxruntime' in f.name and (f.suffix in ('.dll', '.so', '.dylib') or '.so.' in f.name):
        print('   ', f.name)
```

脚本会打印模型目录和运行库目录，并列出目录里的运行库文件。按第 1 节的表选出 `ocr.runtime` 要填的那个文件。

建议把 `ocr-files` 和整个运行库目录一起移到固定位置，例如 Windows 的 `%LOCALAPPDATA%\SEU\LectureReserve\models`，之后再填路径。删除 `ocr-venv` 前，务必先把运行库目录拷出来。

> pip 装的 `onnxruntime` 与当前 Python 的架构一致。程序是 ARM64 版时，要用 ARM64 的 Python 来准备运行库；x64 Python 装出来的库，ARM64 程序加载不了。

## 3. 填写路径

三选一，效果相同（都写入当前 `config.json`）：

- **交互菜单**：选 `配置验证码识别`（或在 REPL 输入 `/ocr`），选"本地 ONNX 模型"后依次填写三个**完整路径**。
- **命令行**：

  ```powershell
  seu-lecture-reserve config set ocr.model   "E:\ocr\common_old.onnx"
  seu-lecture-reserve config set ocr.charset "E:\ocr\ddddocr-charset.json"
  seu-lecture-reserve config set ocr.runtime "E:\ocr\onnxruntime\capi\onnxruntime.dll"
  ```

  `config set` 会检查文件是否存在；文件暂时不在时可加 `--force`。
- **只用于本次**：`book` 加 `--ocr-model`、`--ocr-charset`、`--ocr-runtime`，不写回配置。

WSL 访问 Windows 磁盘时路径写成 `/mnt/e/...`，但运行库必须是 Linux 的 `.so`，不能用 Windows 的 DLL。

## 4. 验证（都不联网）

```powershell
seu-lecture-reserve ocr path                        # 三个路径及是否存在
seu-lecture-reserve ocr check                       # 实际加载模型、字符表和运行库
seu-lecture-reserve ocr test --image captcha.png    # 可选：对一张验证码图片做离线识别
```

三个文件都存在时 REPL 底栏显示 `[OCR:就绪]`，路径失效时显示 `[OCR:路径失效]`；底栏只检查文件是否存在，能否加载以 `ocr check` 为准。`doctor` 也会一并检查 OCR。

## 5. 常见问题

| 现象 | 处理 |
| --- | --- |
| `ocr path` 显示文件不存在 | 文件被移动或删除；重新填写路径 |
| `Cannot initialize ONNX Runtime` 或加载动态库失败 | 运行库与程序的系统或架构不匹配，或同目录的 providers 库没有一起拷过来 |
| `Expected one OCR input named input1` | `ocr.model` 填的不是 `common_old.onnx` |
| 字符表报错 | `ocr.charset` 不是本文脚本导出的 JSON，或文件不完整 |
| macOS 提示无法验证开发者 | 对下载的程序执行 `xattr -d com.apple.quarantine seu-lecture-reserve` 后再运行 |
| 识别出的不是 4 位数字 | 程序不会补零或纠正，本次尝试按失败计；每场最多重试 `booking.captcha_retries` 次（默认 2） |

识别不保证 100% 正确：开发阶段 14 张样本对了 11 张。预约结果一律以学校的预约记录核验为准。

## 6. 更换模型

换模型只需要把 `ocr.model` 和 `ocr.charset` 指向新文件（运行库不用动），然后运行 `ocr check`。程序对模型格式做严格检查，不符合就直接报错、不会凑合使用：

| 检查项 | 要求 |
| --- | --- |
| 模型输入 | 只有一个输入，名为 `input1`，float32，形状 `[N,1,64,W]`（灰度、高 64、宽度可变） |
| 模型输出 | `[T,1,类别数]`，类别数必须等于字符表项数，按 CTC 解码 |
| 字符表 JSON | 含 `charset`、`word`、`image`、`channel`；要求 `word=false`、`image=[-1,64]`、`channel=1` |
| 字符表内容 | 2–100000 项；第 0 项为空字符串（CTC blank），其余各项非空且不重复 |
| 识别结果 | 只接受 4 位 ASCII 数字 |

字符表大小不限，只认数字的自训模型也能加载。`ocr check` 会用空白图实际推理一次，模型输出类别数与字符表不一致时当场报错，不会等到预约时才失败。可以用 [Netron](https://netron.app/) 打开 `.onnx` 文件，查看输入名和形状。

### 可以尝试的模型

| 模型 | 获取方式 | 能否直接使用 |
| --- | --- | --- |
| ddddocr 默认模型 `common_old.onnx` | 第 2 节脚本导出 | 可以（已验证） |
| ddddocr Beta 模型 `common.onnx` | 同一个 pip 包内；导出脚本改用 `ddddocr.DdddOcr(beta=True, show_ad=False)`，复制 `common.onnx`，并去掉 `assert` 那一行 | **未验证**：以 `ocr check` 的结果为准 |
| 用 [dddd_trainer](https://github.com/sml2h3/dddd_trainer) 自己训练的数字验证码模型 | 收集并标注学校验证码后训练，`ImageHeight: 64`、`ImageChannel: 1`、`Word: false`；训练完成后自动导出 ONNX；`ocr.charset` 填配套的字符表 JSON（需含 `charset`、`word`、`image`、`channel` 四个字段） | **未实测**：程序已不限制类别数；若导出字符表的 blank 不在第 0 位或输入名不是 `input1`，`ocr check` 会报错 |

PaddleOCR、Tesseract 等其他 OCR 的预处理方式和输出格式都不同，不能直接替换。

换模型前先保留原来的两个文件；新模型 `ocr check` 不通过或识别变差时，把路径改回即可。识别好坏可以用 `ocr test --image <图片>` 对几张保存下来的验证码对比，不必真的去预约。

### 相关链接

- ddddocr 源码与模型：<https://github.com/sml2h3/ddddocr>（包内 `ddddocr/` 目录含 `common_old.onnx`、`common.onnx`）
- ddddocr 1.6.1（本项目验证的版本）：<https://pypi.org/project/ddddocr/1.6.1/>
- dddd_trainer（训练并导出 ddddocr 格式模型）：<https://github.com/sml2h3/dddd_trainer>
- ONNX Runtime 发布页（也可直接下载运行库，不经 pip；建议选与本文相同的 1.31.x，其他版本未验证）：<https://github.com/microsoft/onnxruntime/releases>
- Netron（查看 ONNX 模型结构）：<https://netron.app/>

## 7. 改用 VLM 接口识别（可选）

除了本地模型，也可以把验证码发给支持图片输入的大模型识别，接口为 OpenAI 兼容的 Chat Completions（`{OPENAI_BASE_URL}/chat/completions`）。不需要准备上面三个文件。

**1. 写 `.env`。** 放在数据目录（Windows 为 `%LOCALAPPDATA%\SEU\LectureReserve\data\.env`，可用 `config path` 查看数据目录）或运行程序时的当前目录：

```dotenv
OPENAI_API_KEY=sk-...
OPENAI_BASE_URL=https://api.openai.com/v1   # 可选，默认即此；也可填其他兼容服务
SEU_VLM_MODEL=<支持图片输入的模型名>          # 必填
SEU_VLM_REASONING_EFFORT=low                 # 可选：取值看服务，如 minimal/low/medium/high/max
SEU_VLM_TIMEOUT=15                           # 可选：单次请求超时秒数，默认 15
SEU_VLM_MAX_TOKENS=                          # 可选：回复长度上限，默认不发送
```

| 变量 | 说明 |
| --- | --- |
| `OPENAI_API_KEY` | 接口密钥。本机模型服务不需要时可不填，此时不发送 `Authorization` 头 |
| `OPENAI_BASE_URL` | 接口根地址（如 `https://api.openai.com/v1`），也可直接填完整的 `…/chat/completions`。`https://` 或 `http://` 均可（`http` 会明文传输密钥，只建议用于本机服务） |
| `SEU_VLM_MODEL` | 模型名，必须支持图片输入 |
| `SEU_VLM_REASONING_EFFORT` | 原样作为 `reasoning_effort` 发送，不填则不发送；可用取值因服务而异，不支持的取值由接口报错。只有推理模型支持，普通模型填了可能报 HTTP 400。验证码简单，推理模型建议 `minimal` 或 `low`，速度快得多 |
| `SEU_VLM_TIMEOUT` | 超时按一次失败尝试计，换新验证码重试 |
| `SEU_VLM_MAX_TOKENS` | 原样作为 `max_tokens` 发送。推理模型的推理过程也计入上限，设太小会拿不到答案，不确定就不填 |

也接受常见的同义变量名，已有的 `.env` 不用改名：地址可写 `OPENAI_API_BASE`，模型名可写 `OPENAI_MODEL` 或 `MODEL_NAME`，推理强度可写 `OPENAI_REASONING_EFFORT` 或 `REASONING_EFFORT`；同时出现时，上表中的名字优先。

读取顺序：进程环境变量 > 当前目录 `.env` > 数据目录 `.env`。注意终端里已有的 `OPENAI_API_KEY` 等环境变量会覆盖 `.env`。

**2. 切换识别方式**：交互菜单 `配置验证码识别` 选"VLM 接口"，或 `config set ocr.engine vlm`。切回本地：`config set ocr.engine onnx`。只想本次使用：`book --ocr-engine vlm`。

**3. 检查**：

```powershell
seu-lecture-reserve ocr check                      # 检查 .env 是否完整，不联网
seu-lecture-reserve ocr test --image captcha.png   # 实际调用一次接口，显示结果和耗时
```

**行为与限制**

- 发送内容只有验证码图片和固定提示词，不含学号、Cookie 或讲座信息。每次预约开始前会提示图片将发到哪个主机。
- 回复去掉首尾空白后必须正好是 4 位数字；`0472.`、`答案是0472` 等都按失败计（不从文字里抽取数字），在验证码重试次数内换新图重试。
- 接口超时、HTTP 错误都按一次失败尝试计，不会额外重试。出错时原样显示接口返回的错误信息（如模型名不对时服务给出的可用模型列表），其中的密钥会被替换为 `***`，最长显示 1000 字。
- 程序只读取 `.env`，不会写入或保存 API Key；`config show`、`doctor`、日志都不显示密钥。`.env` 是明文文件，请自行保管，不要提交到仓库（本仓库的 `.gitignore` 已排除 `.env`）。
- 网络往返通常要数秒，比本地模型（毫秒级）慢得多；开放时刻抢座时请权衡。走代理与否跟随 `network.system_proxy`。
- 费用按所用服务计费，每次识别一次请求。

提示词（`src/vlm.rs` 中的 `SYSTEM_PROMPT`）要求模型：图片中恰好 4 个数字，忽略干扰线和噪点，只回复 4 个数字，保留前导零，不确定时给出最可能的数字。

## 8. 验证范围

Windows x64 与 Linux x64（WSL2）已用上述本地模型流程实测。VLM 接口识别 2026-12-09 用 `deepseek-flash` 实测了 3 张已知答案的学校验证码：默认推理强度对 1 张（耗时 1.4–7.4 秒），`low` 对 1 张，`max` 对 0 张，同样 3 张 ddddocr 全对。样本极少，仅说明接口可用；就这批验证码而言，本地模型更准也更快。Windows ARM64、Linux ARM64 和 macOS 只做了编译，OCR 运行库加载**未实测**；遇到问题请附上 `ocr check -v` 的输出反馈。

模型与运行库分别适用 [ddddocr](https://github.com/sml2h3/ddddocr) 和 [ONNX Runtime](https://github.com/microsoft/onnxruntime) 的许可。
