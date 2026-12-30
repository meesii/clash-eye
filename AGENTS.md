# Agent 规则（clash-eye）

> 本文件作为 `clash-eye` 项目的工程约定，适用于本仓库的 Rust 后端、React/TypeScript 前端及部署配置。
> **优先级**：遵守系统、开发者和用户的明确指令；架构与接口契约以 `docs/design.md` 为准，代码不得擅自偏离设计。

## 语言与环境

- **所有回复必须使用简体中文**（解释、方案、commit message、PR 描述）；代码、命令、技术术语、专有名词保持英文原文。
- 本机开发默认使用 PowerShell（`pwsh`）；不使用 Bash 专用语法。
- 缩进：前端 TS/TSX/CSS/JSON 默认 4 空格（对齐 `wechat-desk-admin`）；Rust 遵循 `rustfmt` 默认 4 空格。

## 1. 代码原则

- **任务目标优先**：修改前先沿实际调用链确认数据来源、状态归属与执行顺序，识别重复处理与不必要等待。
- **文件规模与职责**：单文件建议 1000 行以内，按领域清晰拆分模块；底层数据/采集模块不依赖上层 HTTP 路由或页面模块。
- **复用与封装**：优先复用有效抽象；仅一两处使用的几行逻辑就近内联，不制造薄封装与转发层。
- **避免过度防御**：外部输入（HTTP 参数、Mihomo WS 消息、配置文件）只在入口边界校验一次，内部依赖强类型系统流转，禁止各层重复校验。
- **单事实源**：同一业务事实只存一处；能从已有数据聚合推导出的统计结果不另存冗余计数，临时内存态与进度不写入数据库。
- **批量读写**：高频采集写入通过内存缓冲按周期/条数批量单事务提交 SQLite，禁止逐条开启事务。
- **读取无副作用**：查询接口不写入、不修复、不对账。
- **修根因不打补丁**：发现统计偏差或状态错误先修上游采集/写入逻辑，不在查询端或前端做兜底修正。

## 2. 命名规范

- **自主命名标识符**：变量、参数、函数、方法、对象/结构体字段统一使用 `snake_case`（Rust 原生一致；前端 TS 同样遵守，如 `source_ip`、`upload_bytes`、`get_domain_list`）。
- **必要例外**：
    - React 组件、TypeScript 类型/接口、Rust `struct`/`enum`/`trait` 使用 `PascalCase`。
    - React Hook 使用 `useXxx`，JSX 事件属性使用 `onClick` 等框架约定名。
    - 具名聚合服务对象（前端如 `ApiClient`、`FormatTools`）使用 `PascalCase`，其内部方法仍使用 `snake_case`。
    - 第三方库、外部 Mihomo API 字段（反序列化时通过 `#[serde(rename = "...")]` 映射到内部 `snake_case`）保持外部协议兼容。
- **文件名**：前端文件使用 `kebab-case`（如 `domains-page.tsx`、`domain-detail-sheet.tsx`）；Rust 模块文件遵循 Cargo 约定使用 `snake_case`（如 `collector.rs`、`alert_engine.rs`）。
- **常量**：`SCREAMING_SNAKE_CASE`。
- **禁止无语义单字母命名**，用词保持简单直接（优先 `get`/`list`/`save`/`check`/`info`）。

## 3. 代码写法

- **JS/TS**：无需重新赋值使用 `const`，需要时用 `let`；`if`/`else if`/`else` 均使用完整花括号并分行书写。
- **Rust**：使用 `thiserror` / `anyhow` 清晰分层错误，避免业务热路径中无依据的 `.unwrap()`（除明确不变式并在注释中说明）。
- **API 统一返回格式**：所有自主定义的 `/api/v1/*` 接口统一返回 `{ "code": 0, "msg": "ok", "data": ... }`；业务错误通过明确业务码返回，不吞错误。

## 4. 注释规范

- 禁止无信息量的装饰性分隔线与叙述“做了什么”的废话行内注释；行内注释仅用于解释非显而易见的意图、约束或陷阱（如链式代理去重、WAL 写入节奏）。
- 关键 / 对外 / 复杂函数写清晰文档注释（Rust 用 `///`，TS 用标准多行 JSDoc `/** ... */`，禁止单行 JSDoc）。
