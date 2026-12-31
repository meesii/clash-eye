<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="web/public/logo-dark.svg" />
    <img src="web/public/logo.svg" alt="Clash Eye" height="64" />
  </picture>
</p>

<p align="center">
  面向 <strong>OpenWrt / Mihomo（OpenClash）</strong> 的 <strong>7×24 小时内网流量采集与安全审计平台</strong>
</p>

**Clash Eye** 采用 **Rust 单二进制内嵌 React 19 前端** 架构，常态运行内存仅 **8–15 MB**，专为群晖 NAS 与家用/办公旁路服务器长期挂载设计——用于持续审计内网各设备的域名上传/下载/请求明细、发现潜伏木马（含 `python.exe` / `powershell.exe` 脚本型载荷）向陌生域名静默外传数据，并精准统计各订阅与出站节点的真实流量账单。

---

## 核心特性

- **陌生新域名外传监控与凌晨行为画像**
    - 自动建立全网域名首次出现基线（内置首次启动 **24 小时静默学习期** 防刷屏）。
    - 当新出现的陌生域名累计外传（上传）超过阈值（默认 **5 MB**）时实时生成面板告警，同一未处理域名自动合并更新不刷屏。
    - 设备详情提供 **24 小时上下行时段分布图**，自动高亮 `01:00–06:00` 凌晨无人时段静默上传流量。
- **链式代理（`dialer-proxy`）精准去重**
    - 自动识别并分离真实终端业务连接（`client`）与 Mihomo 内部中转拨号隧道（`tunnel`）。
    - **概览、域名审计、设备视角与安全告警**严格只统计 `client` 真实流量，彻底杜绝链式代理导致总流量翻倍。
    - **订阅与节点账单**同时呈现「业务直出流量」与「作为前置跳板承载的链式隧道流量」，并在实时连接中自动还原完整跳板链路（如 `香港前置节点 → 落地节点`）。
- **双 WebSocket 协同采集（补抓 `<1s` 极短连接）**
    - `/connections` 流：按秒级快照追踪每条 `conn_id` 的实时上下行字节增量与连接关闭落盘。
    - `/logs?level=info` 流：通过 3 秒内存滑窗去重补抓未出现在快照中的毫秒级短连接，确保 C2 心跳探测、短 API 请求数与新域名零漏报。
- **首屏 3D 全球实时连接态势地球**
    - 零第三方重型 3D 库依赖，基于 Natural Earth 斐波那契球面点阵与三维大圆弧投影（SLERP），完美适配浅色 / 深色极简黑白灰双主题。
    - 实时区分国内直连低空弧线、跨洋两段跳板折跃高弧（`内网网关 → 跳板中继 ◆ → 全球落点`）及上下行双向彗星脉冲；点击地球落点即可一键下钻过滤该地区的实时活跃连接。
- **完全离线的全球 IP 归属地与矢量国旗**
    - 单二进制内嵌全球 IPv4 `ip2region_v4.xdb` 离线库（含 16 分片 `RwLock` 热点内存缓存）与 265 枚离线 SVG 矢量国旗，无需请求任何外部 GeoIP 接口，零隐私外泄。
- **轻量、批量落盘与自维护存储**
    - SQLite 开启 WAL 模式，高频采集在内存聚合后按 **5 秒或 500 条** 批量单事务提交，保护 NAS 机械硬盘与 SSD 寿命。
    - 内置每小时滚动清理协程，按「**保留天数上限（默认 180 天）+ 数据库硬水位（默认 8 GB）**」自动分批回收最旧的 `connection_logs`，聚合统计表 `hourly_stats` 与域名画像 `domain_profiles` 永久保留。
- **Windows 进程与 `python.exe` 脚本深度取证伴生端（`windows-agent`）**
    - 纯 Rust + **GPUI (`gpui-kit`)** 原生硬件加速桌面配置工作台，内置 **Windows 系统托盘** 与一键 UAC 提权注册/启停/卸载 `LocalSystem` 后台系统服务（无需记忆任何命令行）。
    - 自动从解释器进程（`python.exe` / `pythonw.exe` / `node.exe` / `powershell.exe` / `cmd.exe` / `rundll32.exe` 等）的完整启动命令行中提炼真实脚本与载荷（如 `python.exe · sync.py`、`-m http.client`、`-c <inline>`），并向上回溯 **3 层父进程唤醒链**（如 `svchost.exe → cmd.exe → pythonw.exe`），在 Web 实时连接与历史取证抽屉悬停即可查看完整路径、启动参数与父进程链。
- **专注审计，安全只读边界**
    - 不修改路由器配置、不切节点、不重载规则；仅在「实时连接」页提供面向异常连接处置的 **单条断连 / 按域名一键全断** 能力。

---

## 系统架构

```mermaid
flowchart LR
    subgraph Router["OpenWrt / Mihomo (OpenClash)"]
        WS1["ws://.../connections"]
        WS2["ws://.../logs?level=info"]
        REST["GET /providers/proxies & /proxies\nDELETE /connections/:id"]
    end

    subgraph ClashEye["clash-eye 单二进制服务 (Rust + Embedded Web)"]
        COL["双 WS 采集器\n链式去重 & 3s 短连补漏"]
        PMAP["节点 → 订阅映射\ndialer-proxy 跳板链解析"]
        GEO["离线全球 GeoIP\n16 分片内存缓存"]
        DET["陌生新域名外传检测引擎"]
        DB[("SQLite (WAL)\nhourly_stats / domain_profiles\nconnection_logs / alerts")]
        API["Axum REST API + HttpOnly Cookie 鉴权\n内嵌 React 19 + Tailwind v4 工作台"]
    end

    WS1 --> COL
    WS2 --> COL
    REST <--> PMAP
    COL --> DET
    COL --> DB
    DET --> DB
    PMAP --> COL
    PMAP --> API
    GEO --> API
    DB <--> API
```

---

## 五大工作台模块

| 模块 | 核心能力 |
| :--- | :--- |
| **概览（首屏 Bento）** | 终端真实总上传/总下载、实时速率、去重请求数、待处理告警；按小时/按天双色柱状与折线趋势切换；上传量 Top 15 域名；**3D 全球实时连接飞线地球**；订阅真实流量分布。 |
| **域名安全审计** | 多维筛选（时间范围、内网设备、订阅归属、仅新域名、异常高上/下比、可信状态、关键字检索），支持标记「可信 / 可疑」与备注，抽屉内查看趋势、来源设备占比与 **180 天后端分页连接明细**。 |
| **内网设备视角** | 按设备汇总总上传、**凌晨上传（01:00–06:00）**、总下载、独立域名数与活跃连接数；支持自定义设备别名与备注，抽屉内展示 24 小时时段分布与设备级连接取证。 |
| **订阅与节点账单** | 自动过滤虚拟 `Compatible` 策略组，精准归属真实机场订阅、自建手动节点与 `DIRECT`；区分业务直出与链式前置隧道真实字节（不做倍率折算），点击节点联动展开消耗 Top 域名。 |
| **实时活跃连接** | 2 秒级实时流向展示（`源设备 → 访问目标/归属地 → 出口策略与完整跳板链 → 实时速率/累计流量/时长`），支持快速检索、暂停刷新、单条断连与按域名一键阻断全部活跃连接。 |

---

## 快速部署（Docker Compose / 群晖 NAS）

### 1. 准备目录与配置文件

在群晖 NAS（例如 `/volume1/docker/clash-eye`）或 Linux 宿主机创建目录，并新建 `config.toml`（建议 `chmod 600 config.toml`）：

```toml
[server]
listen = "0.0.0.0:8090"
password = "请修改为高强度登录密码"
session_secret = ""

[mihomo]
api_url = "http://192.168.1.1:9090"
secret = "你的-Mihomo-External-Controller-Secret"
provider_sync_secs = 300

[storage]
db_path = "/data/data/clash-eye.db"
retention_days = 180
max_db_size_mb = 8192
flush_interval_secs = 5

[alert]
new_domain_window_hours = 168
upload_threshold_mb = 5
warmup_hours = 24
```

### 2. 使用 Docker Compose 构建并启动

在项目根目录（或群晖 Container Manager 项目中）使用 `docker-compose.yml`：

```yaml
services:
  clash-eye:
    build: .
    image: clash-eye:latest
    container_name: clash-eye
    restart: unless-stopped
    ports:
      - "8090:8090"
    environment:
      - TZ=Asia/Shanghai
      - CLASH_EYE_CONFIG=/data/config.toml
    volumes:
      - /volume1/docker/clash-eye:/data
```

启动服务：

```bash
docker compose up -d --build
```

浏览器访问 `http://<NAS_IP>:8090`，输入 `config.toml` 中设置的 `password` 即可进入审计工作台。

### 3. 支持的环境变量覆盖

所有核心参数均可通过环境变量覆盖 `config.toml` 中的同名配置：

| 环境变量 | 说明 | 示例 |
| :--- | :--- | :--- |
| `CLASH_EYE_CONFIG` | 配置文件路径 | `/data/config.toml` |
| `CLASH_EYE_LISTEN` | HTTP 监听地址与端口 | `0.0.0.0:8090` |
| `CLASH_EYE_PASSWORD` | Web 面板独立登录密码 | `your-strong-password` |
| `CLASH_EYE_SESSION_SECRET` | Cookie HMAC 签名密钥（留空则自动生成并持久化 `.session_secret`） | 留空即可 |
| `CLASH_EYE_MIHOMO_URL` | OpenWrt / Mihomo External Controller 地址 | `http://192.168.1.1:9090` |
| `CLASH_EYE_MIHOMO_SECRET` | Mihomo API 访问密钥（Bearer Secret） | `your-mihomo-secret` |
| `CLASH_EYE_DB_PATH` | SQLite 数据库存储路径 | `/data/data/clash-eye.db` |

---

## OpenClash / Mihomo 采集完整性提示

- `clash-eye` 通过 Mihomo 内核的 External Controller 接口采集经过内核转发的连接。
- 如果你在 OpenClash 中开启了内核外层面的「**绕过中国大陆 IP**」（流量在 iptables / nftables 层直接绕过 Mihomo 内核），那么国内直连流量将不会进入 Mihomo，面板中也只会看到海外/代理流量。
- 若希望**同时审计国内与海外全部域名流量**，建议关闭内核外绕过开关，交由 Mihomo 内部规则（如 `GEOIP,CN,DIRECT` / `RuleSet -> DIRECT`）分流直出。

---

## 本地开发与构建

### 环境要求

- **Rust**：`1.85+`（Edition 2024，`rusqlite` 已启用 `bundled` 内置编译 SQLite，无需系统安装依赖）
- **Node.js**：`22+`

### 编译单二进制（内嵌前端）

```powershell
# 1. 构建前端静态资源（输出至 web/dist）
cd web
npm ci
npm run build
cd ..

# 2. 运行后端单元测试
cargo test

# 3. 编译生产级单二进制（自动通过 rust-embed 内嵌 web/dist 与离线 GeoIP 库）
cargo build --release
```

编译产物位于 `target/release/clash-eye`（Windows 下为 `target\release\clash-eye.exe`）。复制 `config.example.toml` 为 `config.toml`（已被 `.gitignore` 忽略）并填入本地路由器测试地址后直接运行即可。

### 编译 Windows 桌面伴生端（`windows-agent`）

```powershell
cd windows-agent
cargo build --release
```

编译产物为单文件 `windows-agent\target\release\clash-eye-agent.exe`（无黑框窗口、内嵌 16–256px 18 档多尺寸高清图标）：
1. 双击打开 **WinUI 3（Windows 11 Mica 云母材质）** 风格设置小窗，填写群晖 **Clash Eye** 服务地址与访问密钥，点击「**保存并测试**」；
2. 点击「**安装服务**」（自动弹出 Windows UAC 授权注册开机自启 `ClashEyeAgent` 系统服务），关闭窗口后可隐藏驻留系统托盘或直接退出界面交由后台服务 7×24 小时静默上报。

---

## 目录结构

```text
clash-eye/
├── Cargo.toml                 # 服务端 Rust 工程与依赖定义
├── Dockerfile                 # 多阶段构建（Node 前端打包 -> Rust 编译 -> Debian Slim 运行时）
├── docker-compose.yml         # 容器编排模板
├── config.example.toml        # 配置文件模板
├── server/
│   ├── assets/
│   │   └── ip2region_v4.xdb   # 内嵌全球 IPv4 离线归属地库
│   └── src/
│       ├── auth.rs            # 常量时间密码校验与 HttpOnly Cookie HMAC 会话
│       ├── collector/         # /connections 与 /logs 双 WS 采集、链式去重与批量写库
│       ├── detector/          # 陌生新域名外传阈值告警引擎
│       ├── geoip.rs           # xdb 离线解析与 16 分片读写缓存
│       ├── geo_coords.rs      # 全球国家/省会/数据中心经纬度与跳板枢纽坐标映射
│       ├── mihomo/            # Mihomo REST 客户端与节点订阅/跳板拓扑缓存
│       ├── routes/            # /api/v1/* REST 接口与内嵌前端 SPA 静态服务
│       └── storage/           # SQLite WAL Schema、聚合查询与 180 天/8 GB 滚动清理
├── web/
│   ├── public/                # 品牌 LOGO 与 SVG Favicon
│   ├── vite.config.ts         # 前端分包配置与离线 SVG 国旗构建插件
│   └── src/
│       ├── components/        # 顶栏、3D 实时地球、双色图表、三大取证抽屉与基础 UI 组件
│       ├── hooks/             # 主题切换与后台标签页可见性节能轮询 Hook
│       ├── lib/               # API 客户端（含内存 SWR 缓存）、格式化工具与强类型契约
│       └── pages/             # 概览、域名、设备、订阅账单、实时连接五大工作台
└── windows-agent/
    ├── assets/                # 16-256px 多尺寸 Windows 图标与浅/深主题标识资源
    └── src/
        ├── agent_window.rs    # GPUI (gpui-kit) 极简连接与后台服务配置小窗
        ├── tray_host.rs       # 原生 Win32 系统托盘图标与右键快捷服务菜单
        ├── service_control.rs # Windows SCM 系统服务安装/启停/卸载与 UAC 提权执行
        ├── process_inspector.rs # 进程路径、NtQuery 完整命令行、Python 脚本提炼与父进程链
        └── socket_collector.rs  # 150ms 内核套接字增量扫描与 2 秒批量上报
```

---

## License

MIT
