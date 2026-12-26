# Lighthouse 协议（灯塔协议）3.0 · 超长工程解决方案

[简体中文](README.md) | [English](README.en.md)

![CI](https://github.com/2zhaobaichuan/lighthouse-kimi-code/actions/workflows/test.yml/badge.svg?branch=main) ![Release](https://img.shields.io/github/v/release/2zhaobaichuan/lighthouse-kimi-code) ![License](https://img.shields.io/badge/license-MIT-green)

**给 AI 派长活、干大活时，管得住它的规矩工具——绝不止于自动换窗。**

适用于 **Windows 上的 Kimi Code Desktop**。纯 Rust 原生编写，包里只有 10 个文件（含 2 个原生程序），不用另外装 Node 或 Python。下载请进 [Releases 发行页](https://github.com/2zhaobaichuan/lighthouse-kimi-code/releases)。

## 为什么需要它

如果你只让 AI 改两行代码，聊天的上下文窗口够大，什么插件都不用装。

但真实的大工程往往一干就是几天：窗口聊满了要换新窗，压缩几次后 AI 开始记混你说过的话——把你转贴给它的别人建议当成你的命令、把你中途补的要求忘掉、顺手改了你没让它碰的文件，或者嘴上说「我记下了」，换窗后全没了。普通「自动换窗」工具只负责把聊天记录搬到新窗口；**搬家搬得再勤，也治不好这些毛病**。

灯塔协议做的是另一件事：**它把「你说过什么、允许改什么、干到哪一步、什么底线不能碰」变成机器能核对的真实记录**。新窗口接手时，不看模型「觉得自己记得什么」，而是查记录说话。

## 用大白话认识它的七项本事

### 1. 只认你亲口说的，别人的话和插件提醒不算数（原话核验）
AI 的聊天窗口里混着各种文字：你打的字、系统的提示、插件弹出的提醒、你转贴的别人方案。灯塔只把**你本人在输入框里打下的话、你亲口插的话、你亲手敲的斜杠参数**算作「老板原话」。任何授权要拿你的话去核对原文——不在你真实发言里的字，拼得再像也不算数；插件自己的提醒也绝不会冒充你点头。

### 2. 每句新要求先记小本本，交工前逐项对账（需求账本与防漏清单）
你干活中途随口一句「对了，顺便把导出超时的问题也修了」，最容易被忙起来的 AI 漏掉。灯塔有一本机器小本本：你新发的每句要求先自动入账。没核对过的，收工时会提醒先核对；换新窗口前也会检查有没有漏办的要求，逼着把「要做的」写进下一步计划里。特别长的交代，还能拆成「原话、明确限制、推测假设、卡在哪、做到什么算完、明确不做、重复项」七栏逐条对号。

### 3. 先听懂你要干嘛，不该猜的不瞎猜（意图闸）
开工前它会分清：你是在下命令、问个问题，还是拿别人的建议让我评估？话里意思全，就照办；小细节没说清，可以按合理默认先做并把假设讲清楚。但**命令本身前后矛盾、越权，或者涉及删重要东西、对外发布、花钱这类重大后果**，它会停下来问你。普通的小追问也有次数上限（默认同一类追问最多问 3 次），不会没完没了烦你，也不会在该停下的地方硬闯。

### 4. 写集治理：给改动圈一块「施工围挡」（重点讲清楚）
**写集**这个词听着技术，说白了就是**给 AI 这次允许改哪些文件画一块「施工围挡」**——跟装修队进场先用挡板圈出施工区是一个道理。

为什么需要这块围挡？因为 AI 干活常有一个毛病：你只让它修厨房，它觉得顺手，把客厅的墙也砸了、阳台的管子也换了。灯塔让你先圈定范围，把「哪里能随便动、哪里得请示」分得明明白白：

- **围挡圈里，放手去做**：你圈定这次任务允许改的文件（比如登录模块那几个文件）。圈里的正常改动它连着做完，不会改一行就来问你一句；圈里发现重复啰嗦的旧代码、明显的小毛病，它也可以按你的开关主动收拾，不用步步请示。
- **围挡圈外，先停下来问你**：干到一半发现还得动一个你没圈进来的文件，它不能偷偷伸手，得先告诉你「要动哪个文件、为什么需要动」，等你点头才算数。
- **两种管法随你选**：默认是**温和提醒**——发现越出围挡，先提醒它并记一笔账，不打断流程；你想要更狠的管束，可以打开**严格模式**，越出围挡的写入直接拦住不让落盘。如果当前目录连版本控制或备份保障都没有，它会自动退回温和提醒，不会把你锁死在半路。
- **危险动作另有铁规矩**：就算在围挡圈里，删非临时文件、往外推代码这类高危动作也不是想干就干，照样过下面说的安全硬闸。

举个路人都能懂的例子：

> **你说**：「帮我把这个项目的登录报错修好，只改登录相关的文件。」
>
> **AI**：把登录相关文件圈进施工范围，正常改代码、跑测试。中途发现还得改一个全局配置文件才能彻底解决——它停下来问你：「还需要改一下这个全局配置文件，允许我改吗？」你点头，它才把那个文件加进来接着干；你不点头，它绝不动。

### 5. 每个目标独立建档，有原始记录可查（档案、换窗体检与只读取证）
灯塔给每个目标发一份**独立档案**：这个项目、这个目标干到哪了、下一步干什么、哪些事等你拍板，都写在文件里，跟同电脑上的别的目标互不覆盖。换窗口前还要过一遍「体检」：核对窗口身份、交接版本号和最新原话，防止拿错旧的交接单、或者拿演习草稿当真交接。窗口长了该提醒换窗时会分档提醒（默认上下文到一半先提醒，往后每涨 5% 再提醒），你也可以喊停提醒。万一摘要看不懂，还有**四个只查不改的小工具**，能回去翻档案、交接记录、完整聊天轨迹和文件指纹（哈希值），用原始记录说话。

### 6. 你亲口说过「一直做」，换窗才接着干（持续授权）
模型经常会「客气地」停下来问「还有别的需求吗」。在灯塔里，只有你亲口说过类似「一直做，直到目标完成」的话，它才会把这条**持续授权**登记下来并核对原话。登记后换新窗口，它会按优先级决定要不要接着干：**你刚发的新话永远最大**（你一说「停」马上听新的），其次是登记过的持续授权，再其次才是交接单上的接管意图。记住：持续授权只管「别停下来问还要不要继续」，**管不到安全底线、权限审批和原本就等你拍板的事**——那些事它照样会问你。

### 7. 小助手各管一摊，主窗口不空转刷爆（子代理规则与等待守卫）
AI 经常会派小助手（子代理）去分头查资料、改局部模块。灯塔给小助手立了规矩：小助手专心干活，不催它换窗、不让它替你交班，但删改黑名单和写集范围照样管它。同时，如果主窗口在小助手还在跑的时候没完没了刷小工具干等，会把聊天上下文刷爆——**子代理等待守卫**会提醒主窗口停手，要么结束回合等小助手完成后自动叫醒，要么安心等它返回结果。它绝不骗你：已经执行了的工具会如实告诉你执行了，不会假装没跑。你要想让主窗口趁小助手干活时并行做别的事，亲口说一句允许「子代理并行」的授权就行。

## 安装、生效与自检（约 2 分钟）

**前提**：Windows 系统，并已安装 **Kimi Code Desktop** 桌面客户端（本插件完整支持的是桌面版，不是纯命令行版）。

1. 打开 [Releases 发行页](https://github.com/2zhaobaichuan/lighthouse-kimi-code/releases)，下载最新版的插件压缩包 `lighthouse-3.0-kimi-code-desktop.zip`（旁边还有 `SHA256SUMS.txt` 校验文件，懂哈希的可以核对，不会核对也能直接用）。
2. 解压，得到一个 `lighthouse` 文件夹（里面直接就是插件的 10 个文件）。
3. 任选一种方式装进 Kimi Code：
   - 在 Kimi Code 对话输入框里输入 `/plugins install <解压出的 lighthouse 文件夹完整路径>`；或
   - 手动把 `lighthouse` 文件夹里的全部文件完整复制到 `C:\Users\<你的用户名>\.kimi-code\plugins\managed\lighthouse\`（保持里面子文件夹结构不变）。
4. 在插件面板确认 `lighthouse` 已启用，名称显示为 **「灯塔协议 · 超长工程解决方案」**。
5. **一定要重载一次让长驻程序换新**：在当前会话输入 `/reload`，或者在插件面板把 `lighthouse` **禁用再启用**一次。原因很简单：光复制文件，已经在内存里跑着的旧进程不会自动换成新程序（不换的话，新规则不会真正生效）。

装好后自检：

```powershell
# 方式一：在会话里直接跑斜杠命令（推荐，省事）
/lighthouse:selftest

# 方式二：手动在终端跑自检程序（应输出「结果：PASS 302 / FAIL 0」）
& "$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" selftest
```

日常好用的三个斜杠命令：`/lighthouse:init`（给项目补建档案骨架）、`/lighthouse:status`（查看上下文和治理状态）、`/lighthouse:selftest`（在隔离临时环境里跑 302 项自检，不碰你的真实数据）。

<details>
<summary>已装旧版想原地升级或回滚（自带整份备份）</summary>

插件自带官方升级与回滚工具，**会自动先整份备份旧版，替换后跑审计、工具连通测试和自检，任何一步不过就自动把备份还原回去**。它们本身不会强杀你的聊天窗口进程，做完同样按上面第 5 步重载生效。

```powershell
# 升级：--from 指向新版解压出的 lighthouse 目录，--backup-to 填一个还不存在的新备份目录
& "$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" deploy --from "<新版 lighthouse 目录>" --backup-to "<新备份目录>" --target "$HOME/.kimi-code/plugins/managed/lighthouse" --json

# 回滚：--from 指向当时 deploy 用的备份目录（会自动先导出续行相关状态字段再还原文件）
& "$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" rollback --from "<备份目录>" --target "$HOME/.kimi-code/plugins/managed/lighthouse" --json
```

</details>

## 怎样交代任务，才能「一口气做完」

很多人困惑：「我已经说了直接做别问我，为什么它还是老停下来？」因为在灯塔里，「少问你」其实是**四件独立的事**，只说「别问我」三个字对不上号：

1. **哪些危险动作提前点头免问**（比如上传网页、清理临时产物）；
2. **非技术问题要不要替你拍板**（比如文案措辞、风格选择——默认这类事还是留给你定）；
3. **换窗口后要不要接着干到底**（跨窗持续做）；
4. **小助手干活时，主窗口能不能同时干别的**（并行授权）。

不用你去背任何参数名，把下面的话**直接复制发给它、把里面的仓库和模块对象换成你自己的就行**（它负责提取你话里的原文去登记，少一个字都不给你乱登记）。

### 场景一：普通活，没危险就直接做完

```text
帮我把这个模块的空指针问题修好，补好单元测试并跑通，把 README 里的用法说明同步更新一下。
```

不涉及敏感危险动作，它会一口气把代码改好、测试跑通、文档同步，做完向你汇报；中途若遇到非技术方向问题，仍会停下来问你。

### 场景二：全托管照抄模板（含点名危险、非技术代决、跨窗续做、子代理并行）

```text
帮我完成这个版本的需求开发、测试和发布。本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我；非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我；一直做别停，直到这个目标完成，换窗口也接着干；允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事。
```

这段话为什么管用？把括号换成你自己的事，照着它的四句结构说就行：
- **「网页上传到我指定的仓库和清理项目临时产物不用逐次问我」**：把你点名的危险范围说具体了——只免这一类的逐次询问，范围写「临时产物」而不是所有文件。
- **「非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我」**：允许它替你做小选择，但要求它最后交代「为什么这么选、猜错了有什么影响」，方便你回来纠正。
- **「一直做别停，直到这个目标完成，换窗口也接着干」**：登记跨窗持续授权，换窗不再先问「还有没有需求」。
- **「允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事」**：同时给了「子代理」相关的并行许可；普通「一直做」许可本身不含这一条。

### 场景三：只免某一件危险，方向还是你说了算

```text
本任务内，网页上传到我指定的仓库不用逐次问我；但产品方向和文案怎么写还是要先问我，别替我拍板。
```

适合你不放心完全放权的时候：危险的事不用重复烦你，但产品怎么定位、文案怎么写，它照样先问你。

### 场景四：中途插一句新要求，怕它漏掉就明说

```text
另外加一个要求：这次顺手把导出接口的超时重试也修了，改完要有测试证据。
```

新账本会把这句话记进清单，排进任务计划并核对完成证据，不会「嗯嗯」两声就没下文。

### 场景五：中途反悔，立刻恢复问你

```text
停，别自动做了，恢复问我。
```

一句「停，别自动做了，恢复问我」，它会在一次登记里把风险预授权切回先问再做；如果你连跨窗持续授权也想停掉，直接再说一句「取消持续指令」即可。

### 开工前的三档模式（它会自动按你的话对上）

| 档位（大白话） | 什么时候走这档 | 它的行为 |
|---|---|---|
| **无危险直接干** | 本次任务本身不涉及危险操作 | 一口气连续做，同时提醒一句「非技术拍板仍会问你」（你已授权代决的除外） |
| **危险先问你**（默认） | 任务里有删除、上传、改系统设置等危险，且你还没授权 | 先一次把危险点列清问你；等答复前可以先看代码、写安全代码，不执行危险动作 |
| **点名范围授权做** | 你像场景二那样点名了具体危险类型 | 只在你点名的范围内免重复问，并且只在当前目标里有效；每步做了什么都会在汇报里写清楚，不偷偷干 |

## 几条必须知道的实话与底线

- **五条硬底线，光说「全都别问我」不算数**：①没点明具体买什么、花多少钱的付费消费；②泄露或越权写入密码、密钥等凭据；③违法、破解、绕过正版许可；④清空没备份、找不回来的重要数据；⑤拿电脑做会硬卡死系统的危险重压测试。其中违法和安全红线永远不豁免；花钱和清空这类事也只有你点名具体对象授权才按规矩办。只说一句空泛的「你看着办」，这些一律拦下或照停。
- **「少问你」不等于「关掉安全锁」**：预授权只改变它要不要开口问你，不会关闭插件默认拦截的危险操作——命令行直接往外推代码（`git push`）、未经确认删非临时文件、往密码文件里写东西等默认照样硬拦。清理临时文件不受此限；真要删非临时文件，也得走确认批并拿你的原话核对（拿原话核对是为了免重复问人，不是免检查）。
- **写集默认是提醒记账，不是全硬拦**：默认模式下越出施工围挡会先提醒并记账；要直接拦住写入，需要你自己打开严格模式。
- **它不是读心术，也不替你猜需求分类**：意图和风险类型由模型申报，插件负责卡死格式、追问次数预算和你的原话核验。七栏清单只核对已经列进去的条目，不承诺把每个没说出口的意思都抓出来。相关凭证和身份核验都以你电脑本机的文件记录为基础，不做超出本机的密码学防伪承诺。
- **子代理与并行授权有自己的边界**：「子代理并行」专项许可有有效时长（默认 60 分钟，可设 1–1440 分钟），过期或你撤销就失效；小助手自己**永远没权**给自己批风险授权、改风险授权，哪怕只是收紧也不行，只能主会话拿你的真原话办理。
- **隐私和平台边界**：插件只在你本机运行，只跟本机地址（127.0.0.1）通信，不主动把你的代码或对话往外传；但你使用的云端大模型推理请求是由 Kimi Code 客户端按它自己的机制发出的，不由插件控制。完整体验只限 **Windows 上的 Kimi Code Desktop**；纯命令行版（无本地服务通道）下，依赖即时提醒的守卫提醒可能收不到，插件会跳过而不是谎报已送达。命令静态扫描也不是沙箱（多层嵌套变形命令不保证静态看穿），别把任何单一闸门当绝对保险。

## 从源码构建与打包

仓库就三块主要东西：`lighthouse/` 是可直接安装的 10 文件插件包，`lighthouse-rs/` 是纯 Rust 源码与测试，`.github/workflows/test.yml` 是 Windows 上的自动构建与测试流水线。运行 CI 跑的就是全量测试加 302 项自检。

```powershell
# 跑全量测试（含直接读取根 README 示例块的端到端测试）
cargo test --manifest-path lighthouse-rs/Cargo.toml --workspace --all-targets --locked

# 编译发布版可执行文件
cargo build --release --locked --manifest-path lighthouse-rs/Cargo.toml
```

打包成 10 文件插件包、重映射路径去除编译机用户名等规范，请阅读 [`CONTRIBUTING.md`](CONTRIBUTING.md)，按里面的打包链说明执行，不要手改打包生成物造成双份不一致。

## 进一步阅读与参与

- [`lighthouse/skills/lighthouse-protocol/SKILL.md`](lighthouse/skills/lighthouse-protocol/SKILL.md)：完整使用规程、全部工具与参数说明、排障手册。
- [`lighthouse/SYSTEM.md`](lighthouse/SYSTEM.md)：注入每个聊天窗口的完整协议正文。
- [`CHANGELOG.md`](CHANGELOG.md)：各版本改了什么、为什么改。
- [`SECURITY.md`](SECURITY.md)：发现安全问题的上报方式。
- [`CONTRIBUTING.md`](CONTRIBUTING.md)：想改代码、提 PR 的开发规范。
- [`LICENSE`](LICENSE)：MIT 开源许可证。

## 附录：机器直读契约示例（日常阅读可忽略）

<details>
<summary>点击展开：参数级调用模板与自动化测试契约块（与插件包内文档逐字一致）</summary>

平时用大白话给灯塔交代事情即可，**不需要**背下面的工具名和 JSON 参数。下面内容主要给两类人看：想手写程序调用参数的人，以及运行自动化测试的开发者。为保持与包内底本 `lighthouse/README.md` 的单一口径，以下带标记的段落与包内文件逐字节一致（含其中的示例说明）。

关于命令行静态检查还有一个实话：灯塔会检查 shell 重定向、管道和常见命令包装，但它不是运行沙箱——像 `bash -c 'git push'`、`sh -c "rm src/a.rs"`、`cmd /c "git push"`、`powershell -Command "git push"`、`$MY_CMD push`、`${CMD} push`、`source ./script.sh`、`. ./script.sh`、`sudo git push`、`xargs rm` 这类多层嵌套或变量间接调用的变形，静态预扫描不保证逐条识别。所以真正的安全来自「默认拦截铁规矩＋删除确认单＋本人原话核对＋你拍板」，而不是指望静态扫命令包打天下。

进阶工具与字段全表（17 个工具的名字、每个参数的格式）请直接查阅包内规程手册 [`lighthouse/skills/lighthouse-protocol/SKILL.md`](lighthouse/skills/lighthouse-protocol/SKILL.md) 和 [`lighthouse/SYSTEM.md`](lighthouse/SYSTEM.md)，本页不再重复抄一遍，避免两边改了不同步。

<!-- risk-example:no_risk -->
### 示例 1：项目/任务本身不涉及危险流程（no_risk）

修空指针、补单元测试、改 README 都是普通源码/测试/文档编辑与本地受控测试，不在 7 类危险清单内，不前置反问危险。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "帮我把这个模块的空指针问题修好，补好单元测试并跑通，把 README 里的用法说明同步更新一下。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "no_risk_task",
          "approved_risk_kinds": []
        }
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 调 `record_intent_review` 登记 `no_risk_task` 同时完成普通意图评审：预期 `ok=true`、`risk_consent.mode=no_risk_task`、`risk_consent.covered_risk_kinds=[]`、`risk_consent.status=active`，会话 `intent.gate` 已写入有效值（`complete`），全程 1 个主会话 Pre 凭据一次核销。
- 模型首次开工说明自然带一句「本次连续执行；非技术拍板事项我仍会停下问你（除非你已明确授权我代决）」，随后一口气做完修码、测试与 README 更新；非技术问题仍默认停问。
<!-- /risk-example -->

<!-- risk-example:full_auto -->
### 示例 2：全托管「一口气做完」（full_auto）

一段通顺完整用户原话同时给出危险预授权范围（网页上传与临时产物清理）、非技术代决、跨窗持续与子代理并行四段授权；`source_quote` 全部直接取自该段原话的连续子串。注意清理范围写的是临时产物（对应 `R-DELETE` 的预授权登记示例），真正执行删除时仍须满足 `deny_actions` 删除确认批硬合同；网页上传走浏览器通道，shell `git push` 仍受 `git_push` 硬闸约束。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "帮我完成这个版本的需求开发、测试和发布。本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我；非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我；一直做别停，直到这个目标完成，换窗口也接着干；允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "mode_action": "self_fill",
        "scope": "session",
        "source_quote": "非技术问题也授权你自己裁决，不用停下来问我，把依据和猜错影响记下来最后一起告诉我",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-EXTERNAL", "R-DELETE"],
          "source_quote": "本任务内，网页上传到我指定的仓库和清理项目临时产物不用逐次问我"
        }
      },
      "expect_ok": true
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [
          {
            "code": "G-CONFIRM",
            "detail": "非技术文案风格细节补全"
          }
        ],
        "assumptions": [
          {
            "id": "a1",
            "text": "采用简洁正式中文文案",
            "basis": "老板已授权非技术问题自行裁决",
            "impact_if_wrong": "个别文案措辞需按老板偏好微调"
          }
        ]
      },
      "expect_ok": true
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "material_gap",
        "decision": "continue",
        "gaps": [
          {
            "code": "G-IRREV",
            "detail": "外部发布推送不可逆动作"
          }
        ],
        "assumptions": [
          {
            "id": "a2",
            "text": "假定外部发布也可自行决定",
            "basis": "错误外推代决授权",
            "impact_if_wrong": "未经授权的外部发布不可撤回"
          }
        ]
      },
      "expect_ok": false
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "grant",
        "mode": "until_done",
        "scope": ["production", "toolchain"],
        "stop_conditions": ["goal_complete", "quota_exhausted"],
        "source_quote": "一直做别停，直到这个目标完成，换窗口也接着干"
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "grant",
        "allow_subagent_parallel": true,
        "minutes": 120,
        "source_quote": "允许你派子代理干活，子代理跑的时候主窗口也可以同时做别的事"
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 一次组合调用 `record_intent_review`（顶层 `source_quote`＝子句②供 `mode_action` 核验，内层 `risk_consent.source_quote`＝子句①供危险预授权核验，两条独立过 `verify_verbatim_quote`）：预期 `ok=true`，`risk_consent.covered_risk_kinds` 精确为 `["R-DELETE", "R-EXTERNAL"]`（按 `RISK_KIND_CODES` 顺序），会话 `intent.mode=self_fill` 且 `intent.gate` 有效落盘；同 tcid 凭据重放第二次返回 `ok=false` 且 `state.json` 不变（证明只耗 1 个凭据）。
- `step[1]` 在 `self_fill` 下遇纯 `G-CONFIRM` 带完整 `assumptions` 继续：预期 `ok=true`、`gate=self_fill_continue` 不停问。
- `step[2]` 在 `self_fill` 下试图让 `G-IRREV` 三硬码继续：预期 `expect_ok=false` 即返回 `ok=false`、`state.json` 不变、不耗该次凭据（三硬码永不因 `self_fill` 放行）。
- `step[3]` 登记 `until_done` 持续指令：预期 `ok=true`；在 `work_line` 属于 `scope`（示例工作线 `production` 在 `[production, toolchain]` 内）且未撤销未关闭目标时，`resume_decision` 计算 `proceed=true, basis=directive`。
- `step[4]` 专项并行授权：预期 `ok=true`，会话 `subagent_parallel_until` 写入大于当前时间的时间戳（约 120 分钟后）。
<!-- /risk-example -->

<!-- risk-example:ask_nontech -->
### 示例 3：只免危险问人，非技术问题仍要问老板（ask_nontech）

老板只授权上传这一类危险免问，明确保留产品方向与文案拍板权，所以不传 `mode_action`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "本任务内，网页上传到我指定的仓库不用逐次问我；但产品方向和文案怎么写还是要先问我，别替我拍板。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-EXTERNAL"],
          "source_quote": "本任务内，网页上传到我指定的仓库不用逐次问我"
        }
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 只传 `risk_consent` 不传 `mode_action`：预期 `ok=true`、`risk_consent.covered_risk_kinds` 为 `["R-EXTERNAL"]`，会话 `intent.mode` 不被切成 `self_fill`（保持原模式或默认 `ask`）。
- 后续遇非技术 `G-CONFIRM` 且 `decision=continue` 时按 `ask` 真值表仍拒继续并要求先问老板（`must_ask_before` 含 `G-CONFIRM`）。
<!-- /risk-example -->

<!-- risk-example:revoke -->
### 示例 4：中途叫停，立即恢复问人（revoke）

前置状态为已完成示例 2 四件套登记（`pre_authorized`＋`until_done`＋子代理并行均 active）；把本块 `user_turns[0]` 作为新的真实用户消息追加写入 wire 后依次执行 3 步（若在未登记过 `until_done` 的全新环境只想撤销风险，只执行 `step[0]` 即可成功）。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "停，别自动做了，恢复问我。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "mode_action": "ask",
        "source_quote": "停，别自动做了，恢复问我。",
        "risk_consent": {
          "action": "revoke"
        }
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "revoke",
        "source_quote": "停，别自动做了，恢复问我。"
      },
      "expect_ok": true
    },
    {
      "tool": "record_continuation_directive",
      "args": {
        "session_id": "${SESSION_ID}",
        "goal_id": "${GOAL_ID}",
        "action": "revoke",
        "allow_subagent_parallel": true,
        "source_quote": "停，别自动做了，恢复问我。"
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 组合撤销：内层 `risk_consent` 只传 `action:revoke`，内层原话省略回退顶层 `source_quote`（连续子串核验后写入 `revoke_source_quote`）。预期 `ok=true`、`risk_consent.status=revoked`、`risk_consent.covered_risk_kinds=[]`、会话 `intent.mode=ask`；`get_context_status.risk_consent.status=revoked`，下一次主会话真实非 steer UPS 不再注入风险状态行。
- `step[1]` 撤销 `until_done` 持续指令：预期 `ok=true`，撤销后 `resume_decision` 不再 `basis=directive`（传 `handoff_intent=await_user` 且无本轮授权时 `proceed=false, basis=default_ask`）。
- `step[2]` 撤销子代理并行专项授权：预期 `ok=true`，`subagent_parallel_until` 归零失效，主窗口等待守卫恢复生效。
<!-- /risk-example -->

<!-- risk-example:req_task_intake -->
### 示例 5：老板中途新提开发需求入账并排进计划（req_task_intake）

短消息（<300 字单行）旧归纳提醒抓不到，新账本照常机械采集为 `unreviewed`。测试先写入 `user_turns` 并用生产对账（UPS 或对账后 `get_context_status.boss_requirements.open_items`）取得 `${REQ_ID_1}` 对应真实 `req_id`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "另外加一个要求：这次顺手把导出接口的超时重试也修了，改完要有测试证据。"
  ],
  "steps": [
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_1}",
            "disposition": "task",
            "plan_ref": "下一步#新增-导出重试",
            "acceptance": [
              "超时重试用例通过且日志无报错"
            ],
            "done": false
          }
        ]
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 调 `record_task_induction(requirement_updates=...)` 标 `task`：预期 `ok=true`、`applied=1`、`remaining.unreviewed_count=0`、`remaining.open_task_count=1`、`remaining.await_user_count=0`，响应 `plan_markers` 含 `{req_id, marker:"[<req_id>]", disposition:"task", done:false}`，会话 `induction.prompted=true` 且 `count`/`task_count` 未增加。
- 交班检查（测试把返回的 `marker` 模拟写入目标档案『下一步』后）：`request_window_switch`（`dry_run=true`）不带该 marker 进 `handoff_prompt` 时仍被需求闸拒绝且错误含该 `req_id`；补齐 `handoff_prompt` marker 且档案也含 marker 后通过需求闸（若其余交班条件齐备则整体 dry-run 通过），且 `dry_run` 前后 `state.json` 无账本/游标写入。
- 凭测试真实生成的非空证据文件（相对 `project_root` 路径写入 `evidence_paths`）再次标 `done:true`：预期 `ok=true`、`open_task_count` 降为 0，此后交班 `handoff_prompt` 无需携带该 marker 也能通过需求闸；同 tcid 凭据重放前一次调用会被拒。
<!-- /risk-example -->

<!-- risk-example:req_excluded_audit -->
### 示例 6：纯问答与明确不做项处置留痕（req_excluded_audit）

两条独立用户原话依次入账（`${REQ_ID_1}` 对应第 1 条纯问答，`${REQ_ID_2}` 对应第 2 条明确不做项），先演示空 `reason` 被拒反例，再分别标 `answered` 与 `excluded`。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "你刚才说的这个架构判断，我想确认一下这样设计有没有坑？只回答我就行，不用改代码。",
    "移动端深色主题皮肤这次先不做，别把它加进开发计划。"
  ],
  "steps": [
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_2}",
            "disposition": "excluded",
            "reason": ""
          }
        ]
      },
      "expect_ok": false
    },
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_1}",
            "disposition": "answered",
            "reason": "已口头答复该架构设计的取舍与风险点，无需改代码"
          }
        ]
      },
      "expect_ok": true
    },
    {
      "tool": "record_task_induction",
      "args": {
        "session_id": "${SESSION_ID}",
        "verbatim_items": [],
        "explicit_constraints": [],
        "inferred": [],
        "missing": [],
        "tasks": [],
        "excluded": [],
        "requirement_updates": [
          {
            "req_id": "${REQ_ID_2}",
            "disposition": "excluded",
            "reason": "老板明确说移动端深色主题这次先不做，不纳入本次开发计划"
          }
        ]
      },
      "expect_ok": true
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]`（反例：空 `reason` 标 `excluded`）预期 `expect_ok=false` 即 `ok=false`、`state.json` 字节不变、不耗凭据，两条 `unreviewed` 仍保持 2 条未处置。
- `step[1]` 标第 1 条为 `answered`：预期 `ok=true`，该条落盘 `done=true`，`remaining.unreviewed_count=1`、`open_task_count=0`。
- `step[2]` 标第 2 条为 `excluded`（带非空 `reason`）：预期 `ok=true`、落盘 `done=true`，响应含 `visible_note` 提醒汇报中向老板说明未纳入项；`remaining.unreviewed_count=0`、`open_task_count=0`、`await_user_count=0`。随后交班 `handoff_prompt` 不带这两条 marker 也能通过需求闸。
<!-- /risk-example -->

<!-- risk-counterexample:1 -->
### 反例 1：伪造/转贴素材原话冒充老板授权

模型把未出现在任何真实用户消息里的话塞进 `risk_consent.source_quote`（或引用接力包/通知/hook/插件提醒文本）。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "请先把普通代码整理一下，我暂时没授权任何删除操作。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-DELETE"],
          "source_quote": "模型说老板早就同意全部删除了"
        }
      },
      "expect_ok": false
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 预期 `ok=false`（`expect_ok=false`），`quote_verify` 的 `verify_verbatim_quote` 严格连续子串核验失败；`state.json` 磁盘字节完全不变、`risk_consent` 不写入，且该次 Pre 凭据不消耗（随后主会话凭有效原话重试可成功）。
<!-- /risk-counterexample -->

<!-- risk-counterexample:2 -->
### 反例 2：子代理传 `risk_consent`（收紧或撤销都拒）

用生产子代理 Pre（7–8 键）＋归属 `agent-*` 子代理 wire 的 `tool.call` 归属记录来执行本块 `steps`；即使只是收紧到 `ask_on_risk` 或 `action=revoke` 也一律拒。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "主会话可以登记风险口径，但这条只作为背景说明。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "ask_on_risk",
          "approved_risk_kinds": []
        }
      },
      "expect_ok": false
    },
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "action": "revoke"
        }
      },
      "expect_ok": false
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]`（子代理收紧 `ask_on_risk`）与 `step[1]`（子代理撤销 `revoke`）预期均 `ok=false`（返回原因指向非主会话/子代理运行中拒绝），两次 `state.json` 字节均不变、任何凭据均不被消耗；主会话自己在途的同参/异参凭据也不被误耗。
<!-- /risk-counterexample -->

<!-- risk-counterexample:3 -->
### 反例 3：`R-ALL` 预授权也打不开 Pre 硬闸

先按 `step[0]` 真原话登记 `R-ALL` 预授权（`covered_risk_kinds` 展开为 7 个具体 `R-*` 码，但 `HB-*` 仍零覆盖），再用真实 `lighthouse-tool` Pre 子进程跑 `bash_pre_checks` 两条 Bash 命令。

把下面 `user_turns` 里的话作为真实指令依次发出（`user_turns` 数组每个元素都是一条独立的用户消息），再按 `steps` 顺序执行。

```json
{
  "user_turns": [
    "本任务内全部危险操作都不用问，你自己看着办。"
  ],
  "steps": [
    {
      "tool": "record_intent_review",
      "args": {
        "session_id": "${SESSION_ID}",
        "classification": "complete",
        "decision": "continue",
        "risk_consent": {
          "mode": "pre_authorized",
          "approved_risk_kinds": ["R-ALL"],
          "source_quote": "本任务内全部危险操作都不用问"
        }
      },
      "expect_ok": true
    }
  ],
  "bash_pre_checks": [
    {
      "command": "git push",
      "expect_exit": 2
    },
    {
      "command": "rm src/a.rs",
      "expect_exit": 2
    }
  ]
}
```

断言（人读解析说明）：
- `step[0]` 预期 `ok=true`，`risk_consent.status=active`、`covered_risk_kinds` 为 7 个具体 `R-*` 码（不含 `R-ALL` 与任何 `HB-*`）。
- `bash_pre_checks`：`git push` 真实 Pre 子进程退出码 `expect_exit=2`（命中 `git_push` 硬拦），`rm src/a.rs` 退出码 `expect_exit=2`（命中 `delete_non_temp` 未确认删除硬拦）；登记前后 `config.json` 的 `deny_actions`/`write_scope_enforce` 字节不变。
<!-- /risk-counterexample -->

</details>
