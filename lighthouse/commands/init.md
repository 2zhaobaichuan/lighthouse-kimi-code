---
description: 按需补建或修复当前目标的灯塔档案；不是项目启用门槛
---

请按需补建或修复当前目标的灯塔协议 2.8 档案。插件在面板开启后即全局生效，本命令只整理档案，不负责启用项目。

0. 用本窗口 `session_id` 调 `get_context_status`，读取 `goal`；若返回 `ambiguous`，先明确本窗口 session_id/goal_id，不得任选。将 `goal.archive_path` 作为当前目标档案。新目标默认使用项目内 `.lighthouse/goals/` 下的独立 `.md`；已有显式绑定或接力继承的档案保持不变，不得改读其他目标或共享根档案。
1. 如果当前目标档案已存在，先通读并按现状补齐缺口（**必须包含**「七 本项目所需能力（插件 / Skill / MCP）」「八 用户长期指令与阶段目标」「九 当前工作线」三节；没有就补上），不要覆盖已有内容；然后跳到第 3 步。
2. 从**已安装插件**的绝对路径读取九段骨架模板：
   `~/.kimi-code/plugins/managed/lighthouse/assets/接手必读模板.md`
   （若该路径不存在，再在插件目录 `/plugins/managed/lighthouse/assets/` 下找；仍找不到就用技能 `lighthouse-protocol` 里的骨架）
   复制为第 0 步确定的当前目标档案（父目录需先创建），并据实填充：
   - 一 项目最开始的目的：从用户最近的对话里提炼原话方向与目标；
   - 二 已拍板的决策：目前能确认的定案事项；
   - 三 文件地图：列出项目关键文件/目录的绝对路径与一句话说明，写清工作区边界；
   - 四 进度快照：按"已完成 / 进行中 / 下一步 / 等待用户拍板"四栏填写；
   - 五 进度日志：写第一条（注明日期与代笔模型）；
   - 七 本项目所需能力：列出本项目需要的插件 / Skill / MCP（灯塔插件本身不列），逐项写用途、来源、如何验证已加载。**不确定就问用户**；若用户暂时不在，写 `⚠ 待用户确认：本项目所需插件/Skill/MCP`（不要留空，空会被交班门禁判为缺失）；
   - 八 用户长期指令与阶段目标：阶段目标、完成到什么程度暂停、交付节奏、禁止事项、等待拍板事项。不确定同样写 `⚠ 待用户确认：…`。
   - 九 当前工作线（2.2）：本轮是 `production`（项目生产）还是 `toolchain`（技能/插件/脚本）/`maintenance`/`research`；接管意图 `continue`/`await_user`/…；上一窗口改了什么对象、新窗口第一动作、本轮禁止事项。**工作线只定允许域**：`work_line` 填 production/toolchain/maintenance/research/mixed（`toolchain` 不写小说正文）；续行看插件 `resume_decision`（优先级：本轮用户消息授权 > 生效持续指令 > `handoff_intent` > 保守默认，无授权非 production+continue 时先验签、汇报、确认），并保留工作线/接管意图标签供插件解析。
3. 不创建 `.lighthouse/enabled`，也不为了启用协议修改 `AGENTS.md`。若当前目录存在 `.lighthouse/disabled` 或命中 `excluded_paths`，向用户说明它已被显式排除；不要擅自删除标记或修改排除配置。
4. 向用户报告已创建/更新了哪些文件，并提醒：
   - 跨窗口长任务期间遵守八条硬纪律（见插件 SYSTEM.md）；
   - 交班前补齐档案第七、八、九节，否则 `request_window_switch` 会拒绝能力/指令缺失（除非显式 `allow_missing_context`）；工作线缺失默认只警告并按 `await_user` 保守处理（可配置 `relay_require_work_line` 强制）。
