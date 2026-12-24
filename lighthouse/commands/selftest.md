---
description: 运行灯塔插件自检（临时环境全量回归；--real 只读检查真实环境）
---

请运行插件自带的自检脚本，并把结果用简洁表格汇报：

```bash
"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" selftest
```

- Rust 原生自检共 302 项（账 A 274 项＋R 账 28 项）；`--real` 不跑上述全量账本，改为对真实环境做独立少量只读检查（常规 4 项、范围 2–6 项）；默认在临时 `KIMI_CODE_HOME` 造夹具，回归配置/状态损坏保护、测量缓存、接力包与工作线门禁、原样模板负样本、多窗口/多目标识别、目标档案隔离、launch=none/api、目标预注册、API 断连防重放、钩子、状态锁所有权与并发、日志轮转；另覆盖子代理残留回收、测量失效，以及 2.8 的嵌套根嵌套项目根、有效模型 dry-run、完整失败回滚、部分创建保留、人工目标绑定、主会话凭据竞态与剪贴板真实回执；**不会碰真实状态**。
- 若用户想看真实环境的只读体检：`"$HOME/.kimi-code/plugins/managed/lighthouse/bin/lighthouse-tool.exe" selftest --real`（只读，不写状态；独立少量真实环境检查项，常规 4 项、范围 2–6 项，不跑账 A/R 全量回归）。
- 失败时保留临时目录并打印路径，便于排查；把失败项原文贴给用户，不要只报“失败”。

汇报要求：PASS/FAIL 数量、失败项名称与关键错误、是否需要 `/reload` 或禁用→启用插件让新代码生效。
