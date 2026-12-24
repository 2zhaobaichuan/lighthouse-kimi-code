---
description: 查看灯塔换窗助手状态：当前窗口、上下文健康度、活动窗口、交班记录、接力包缺失项
---

请调用 `get_monitor_state` 和 `get_context_status`（优先带本窗口 session_id；同项目多目标可带 goal_id），必要时用同一身份调用 `get_relay_context`，然后向用户汇报：

1. 当前会话、项目目录与目标：`goal_id`、目标名称/说明、目标档案（`cwd_source` 只有 disk/server 可信）；
2. 上下文用量与健康；`unknown`/`unknown_limit` 不得报成健康；
3. 活动窗口与目标清单；若 `ambiguous=true`，顶层不会选中任何会话，必须带明确 session_id/goal_id 重查；
4. 最近交班记录：`from/to`、handoff ID、goal_id、method、status；目标会话的 `activation_status` 是 pending/delivered/prompt_seen 中哪一档，delivered 不等于模型已验签；
5. 接力包缺失项：capabilities/user_directives；缺项提醒补齐当前目标档案第七/八节；
6. 日志大小与轮转状态；
7. 体量报告：archive/board/relay 的 ok/warn/err 与总字符数；err 给出具体瘦身建议。

如果工具不可用（例如插件未启用），请**只读最后 50 行**日志并读取 `state.json` 汇报，不要把 2MB 日志整段读进上下文：

- `tail -n 50 ~/.kimi-code/lighthouse/monitor.log`（或 Read 工具 `line_offset: -50`）
- `~/.kimi-code/lighthouse/state.json`（若很大，先看 `current` 与最近 10 条 `handoffs`）

并提醒用户用 `/plugins` 检查 lighthouse 插件是否启用，改完代码后 `/reload` 或禁用→启用一次。
