use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Path;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::delete;
use chrono::{Local, TimeZone, Timelike, Utc};
use rusqlite::params;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;

use crate::auth::AuthManager;
use crate::collector::{CollectorRuntimeState, ConnKind, LiveConnectionItem};
use crate::config::{AlertConfig, AppConfig, MihomoConfig, ServerConfig, StorageConfig};
use crate::detector::new_domain::evaluate_uploaded_hosts_in_tx;
use crate::geoip::GeoIpService;
use crate::mihomo::client::MihomoClient;
use crate::mihomo::provider_map::ProviderMapCache;
use crate::routes::{AppState, build_router};
use crate::storage::StorageManager;
use crate::storage::schema::SETTING_ALERT_WARMUP_UNTIL_TS;

static TEST_ENV_SEQ: AtomicU64 = AtomicU64::new(1);

struct TestContext {
    temp_dir: PathBuf,
    state: AppState,
    router: Router,
}

impl TestContext {
    fn new(mihomo_api_url: &str) -> Self {
        let seq = TEST_ENV_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir = env::temp_dir().join(format!(
            "clash-eye-api-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).expect("创建测试临时目录失败");

        let db_path = temp_dir.join("clash-eye-test.db");
        let config = Arc::new(AppConfig {
            server: ServerConfig {
                listen: "127.0.0.1:0".to_string(),
                password: "unit-test-secret-pwd".to_string(),
                session_secret: String::new(),
            },
            mihomo: MihomoConfig {
                api_url: mihomo_api_url.to_string(),
                secret: "mock-mihomo-token".to_string(),
                provider_sync_secs: 300,
            },
            storage: StorageConfig {
                db_path: db_path.to_string_lossy().into_owned(),
                retention_days: 180,
                max_db_size_mb: 8192,
                flush_interval_secs: 5,
            },
            alert: AlertConfig {
                new_domain_window_hours: 168,
                upload_threshold_mb: 5,
                warmup_hours: 24,
            },
        });

        let storage = StorageManager::init(&config).expect("初始化测试 SQLite 失败");
        let auth = AuthManager::init(&config).expect("初始化测试 AuthManager 失败");
        let geoip = GeoIpService::init(&db_path);
        let mihomo_client = MihomoClient::new(&config.mihomo).expect("初始化 MihomoClient 失败");
        let provider_map = ProviderMapCache::new();
        let collector_state = CollectorRuntimeState::new();

        let state = AppState {
            config,
            auth,
            geoip,
            storage,
            mihomo_client,
            provider_map,
            collector_state,
        };
        let router = build_router(state.clone());

        Self {
            temp_dir,
            state,
            router,
        }
    }

    async fn send_json(
        &self,
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        auth_header: Option<&str>,
        body_opt: Option<Value>,
    ) -> (StatusCode, Option<String>, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(cookie_str) = cookie {
            builder = builder.header(header::COOKIE, cookie_str);
        }
        if let Some(auth_str) = auth_header {
            builder = builder.header(header::AUTHORIZATION, auth_str);
        }
        let body = if let Some(json_val) = body_opt {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(&json_val).expect("序列化测试 JSON 失败"))
        } else {
            Body::empty()
        };

        let req = builder.body(body).expect("构造测试 HTTP 请求失败");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("路由 oneshot 执行失败");

        let status = resp.status();
        let set_cookie = resp
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|val| val.to_str().ok())
            .map(str::to_string);
        let raw_bytes = to_bytes(resp.into_body(), usize::MAX)
            .await
            .expect("读取响应字节失败");
        let parsed_json: Value =
            serde_json::from_slice(&raw_bytes).expect("响应体应为合法 JSON");

        (status, set_cookie, parsed_json)
    }

    async fn login_and_get_cookie(&self) -> String {
        let (status, set_cookie, payload) = self
            .send_json(
                Method::POST,
                "/api/v1/auth/login",
                None,
                None,
                Some(json!({ "password": "unit-test-secret-pwd" })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(payload["code"], 0);
        assert_eq!(payload["data"]["authenticated"], true);

        let raw_header = set_cookie.expect("登录成功必须签发 Set-Cookie");
        assert!(raw_header.contains("HttpOnly"));
        assert!(raw_header.contains("SameSite=Lax"));
        assert!(raw_header.contains("Max-Age=2592000"));
        raw_header
            .split(';')
            .next()
            .expect("提取 Cookie 键值对失败")
            .to_string()
    }
}

impl Drop for TestContext {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

#[tokio::test]
async fn auth_guard_intercepts_unauthenticated_and_validates_cookies() {
    let ctx = TestContext::new("http://127.0.0.1:9");

    // 免登录白名单接口无需 Cookie 即可正常返回 200
    let (health_status, _, health_body) = ctx
        .send_json(Method::GET, "/api/v1/health", None, None, None)
        .await;
    assert_eq!(health_status, StatusCode::OK);
    assert_eq!(health_body["code"], 0);

    let (sess_status, _, sess_body) = ctx
        .send_json(Method::GET, "/api/v1/auth/session", None, None, None)
        .await;
    assert_eq!(sess_status, StatusCode::OK);
    assert_eq!(sess_body["data"]["authenticated"], false);
    assert_eq!(sess_body["data"]["open_alert_count"], 0);

    // 受保护业务接口未登录一律返回 HTTP 401 与业务码 40100
    for protected_uri in [
        "/api/v1/overview",
        "/api/v1/domains",
        "/api/v1/devices",
        "/api/v1/providers",
        "/api/v1/live/connections",
        "/api/v1/alerts",
        "/api/v1/settings",
    ] {
        let (status, _, body) = ctx
            .send_json(Method::GET, protected_uri, None, None, None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "未拦截 {protected_uri}");
        assert_eq!(body["code"], 40100);
        assert!(body["data"].is_null());
    }

    // 错误密码返回 40100
    let (bad_status, bad_cookie, bad_body) = ctx
        .send_json(
            Method::POST,
            "/api/v1/auth/login",
            None,
            None,
            Some(json!({ "password": "wrong-password" })),
        )
        .await;
    assert_eq!(bad_status, StatusCode::UNAUTHORIZED);
    assert!(bad_cookie.is_none());
    assert_eq!(bad_body["code"], 40100);

    // 正确密码签发 Cookie 并通过后续鉴权
    let cookie = ctx.login_and_get_cookie().await;

    let (authed_sess_status, _, authed_sess_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/auth/session",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(authed_sess_status, StatusCode::OK);
    assert_eq!(authed_sess_body["data"]["authenticated"], true);

    // 篡改签名后立即被拒绝
    let tampered_cookie = format!("{cookie}ff");
    let (tampered_status, _, tampered_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/overview",
            Some(&tampered_cookie),
            None,
            None,
        )
        .await;
    assert_eq!(tampered_status, StatusCode::UNAUTHORIZED);
    assert_eq!(tampered_body["code"], 40100);

    // 退出登录清除 Cookie
    let (logout_status, logout_cookie, logout_body) = ctx
        .send_json(
            Method::POST,
            "/api/v1/auth/logout",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(logout_status, StatusCode::OK);
    assert_eq!(logout_body["data"]["logged_out"], true);
    assert!(
        logout_cookie
            .expect("登出应返回清除 Cookie 头")
            .contains("Max-Age=0")
    );
}

#[tokio::test]
async fn overview_domains_devices_and_provider_billing_prevent_chain_double_counting() {
    let ctx = TestContext::new("http://127.0.0.1:9");
    let cookie = ctx.login_and_get_cookie().await;

    let now_ts = Utc::now().timestamp();
    let cur_hour_ts = now_ts - now_ts.rem_euclid(3600);
    // 在过去 24 小时窗口内寻找一个本地时区属于 01:00..05:59 的整点用于校验夜间上传计算
    let night_hour_ts = (0..24i64)
        .map(|offset| cur_hour_ts - offset * 3600)
        .find(|&candidate_ts| {
            let local_hour = Local
                .timestamp_opt(candidate_ts, 0)
                .single()
                .map(|dt| dt.hour())
                .unwrap_or(0);
            (1..6).contains(&local_hour)
        })
        .unwrap_or(cur_hour_ts);

    {
        let conn = ctx
            .state
            .storage
            .open_write_conn()
            .expect("打开写连接失败");
        let warmup_ended = now_ts - 7200;
        conn.execute(
            "UPDATE app_settings SET value = ?1 WHERE key = ?2",
            params![warmup_ended.to_string(), SETTING_ALERT_WARMUP_UNTIL_TS],
        )
        .expect("更新学习期截止时间失败");

        // 老域名（学习期前已存在）与新出现域名（学习期后首次出现）
        conn.execute(
            "INSERT INTO domain_profiles (host, first_seen_at, last_seen_at, first_source_ip, trust_status, note, updated_at)
             VALUES ('github.com', ?1, ?2, '192.168.1.150', 'trusted', '代码仓库', ?2)",
            params![now_ts - 86_400, now_ts - 60],
        )
        .expect("插入老域名失败");
        conn.execute(
            "INSERT INTO domain_profiles (host, first_seen_at, last_seen_at, first_source_ip, last_dst_ip, trust_status, note, updated_at)
             VALUES ('exfil.bad.example', ?1, ?1, '192.168.1.150', '34.104.191.2', 'unknown', '', ?1)",
            params![now_ts - 600],
        )
        .expect("插入新域名失败");

        // 真实客户端流量（计入概览 / 域名 / 设备 + 订阅 client_bytes）
        conn.execute(
            "INSERT INTO hourly_stats (hour_ts, conn_kind, source_ip, host, provider_name, node_name, req_count, upload_bytes, download_bytes)
             VALUES (?1, 'client', '192.168.1.150', 'github.com', 'mesl', '🇭🇰 香港 04', 96, 4200000, 8100000)",
            params![cur_hour_ts],
        )
        .expect("插入 github 小时统计失败");
        conn.execute(
            "INSERT INTO hourly_stats (hour_ts, conn_kind, source_ip, host, provider_name, node_name, req_count, upload_bytes, download_bytes)
             VALUES (?1, 'client', '192.168.1.150', 'exfil.bad.example', 'local', 'Webshare-USA', 12, 6291456, 1048576)",
            params![night_hour_ts],
        )
        .expect("插入 exfil 小时统计失败");

        // 链式代理前置中转隧道流量（不得计入概览/域名/设备，必须独立计入订阅 tunnel_bytes）
        conn.execute(
            "INSERT INTO hourly_stats (hour_ts, conn_kind, source_ip, host, provider_name, node_name, req_count, upload_bytes, download_bytes)
             VALUES (?1, 'tunnel', '', '8.8.8.8', 'ytoo', '🐰 专线 香港 01', 12, 6500000, 1200000)",
            params![night_hour_ts],
        )
        .expect("插入 tunnel 小时统计失败");

        conn.execute(
            "INSERT INTO connection_logs (
                 conn_id, conn_kind, capture_source, source_ip, source_port,
                 host, dst_ip, dst_port, network, rule, rule_payload,
                 group_name, node_name, provider_name,
                 upload_bytes, download_bytes, started_at, closed_at
             ) VALUES (
                 'conn-uuid-1', 'client', 'ws_conn', '192.168.1.150', 51863,
                 'exfil.bad.example', '34.104.191.2', 443, 'tcp', 'Match', '',
                 'PROXY', 'Webshare-USA', 'local',
                 6291456, 1048576, ?1, ?2
             )",
            params![now_ts - 120, now_ts - 60],
        )
        .expect("插入连接明细失败");
    }

    // 1. 设置设备备注名
    let (alias_status, _, alias_body) = ctx
        .send_json(
            Method::PUT,
            "/api/v1/devices/192.168.1.150/alias",
            Some(&cookie),
            None,
            Some(json!({ "alias": "主力 PC", "note": "书房台式机" })),
        )
        .await;
    assert_eq!(alias_status, StatusCode::OK);
    assert_eq!(alias_body["data"]["alias"], "主力 PC");

    // 2. 校验概览接口：总上传严格只含 client（4_200_000 + 6_291_456 = 10_491_456），绝不翻倍混入 ytoo tunnel
    let (ov_status, _, ov_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/overview?range=24h",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(ov_status, StatusCode::OK);
    let ov_data = &ov_body["data"];
    assert_eq!(ov_data["total_upload_bytes"], 10_491_456);
    assert_eq!(ov_data["total_download_bytes"], 9_148_576);
    assert_eq!(ov_data["total_req_count"], 108);
    assert_eq!(ov_data["unique_domain_count"], 2);
    assert_eq!(ov_data["active_device_count"], 1);
    assert_eq!(ov_data["trend"].as_array().expect("trend 数组").len(), 24);
    assert_eq!(ov_data["top_upload_domains"][0]["host"], "exfil.bad.example");
    assert_eq!(ov_data["top_upload_domains"][0]["is_new"], true);
    assert_eq!(ov_data["top_upload_domains"][1]["host"], "github.com");
    assert_eq!(ov_data["top_upload_domains"][1]["upload_ratio"], 0.52);
    assert_eq!(ov_data["top_upload_domains"][1]["is_new"], false);

    // 3. 校验域名列表筛选（only_new=true 仅返回新域名）与详情抽屉
    let (dom_status, _, dom_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/domains?range=24h&only_new=true&sort_by=upload_ratio&order=desc",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(dom_status, StatusCode::OK);
    assert_eq!(dom_body["data"]["total"], 1);
    assert_eq!(dom_body["data"]["items"][0]["host"], "exfil.bad.example");
    assert_eq!(
        dom_body["data"]["items"][0]["primary_device_alias"],
        "主力 PC"
    );
    assert_eq!(
        dom_body["data"]["items"][0]["last_dst_ip"],
        "34.104.191.2"
    );
    assert_eq!(
        dom_body["data"]["items"][0]["geo"]["country_code"],
        "JP"
    );
    assert_eq!(dom_body["data"]["items"][0]["geo"]["country"], "日本");

    // 验证支持直接按中文归属地关键字（日本）搜索域名
    let (geo_search_status, _, geo_search_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/domains?range=24h&search=%E6%97%A5%E6%9C%AC",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(geo_search_status, StatusCode::OK);
    assert_eq!(geo_search_body["data"]["total"], 1);
    assert_eq!(
        geo_search_body["data"]["items"][0]["host"],
        "exfil.bad.example"
    );

    let (det_status, _, det_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/domains/exfil.bad.example/detail?range=7d",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(det_status, StatusCode::OK);
    assert_eq!(det_body["data"]["last_dst_ip"], "34.104.191.2");
    assert_eq!(det_body["data"]["geo"]["country_code"], "JP");
    assert_eq!(
        det_body["data"]["recent_connections"][0]["geo"]["country_code"],
        "JP"
    );
    assert_eq!(
        det_body["data"]["trend"].as_array().expect("7d trend").len(),
        7
    );
    assert_eq!(det_body["data"]["devices"][0]["alias"], "主力 PC");
    assert_eq!(det_body["data"]["nodes"][0]["node_name"], "Webshare-USA");
    assert_eq!(
        det_body["data"]["recent_connections"]
            .as_array()
            .expect("recent_connections")
            .len(),
        1
    );

    // 4. 校验设备列表与 24 小时凌晨上传画像
    let (dev_status, _, dev_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/devices?range=24h",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(dev_status, StatusCode::OK);
    let dev_item = &dev_body["data"]["items"][0];
    assert_eq!(dev_item["source_ip"], "192.168.1.150");
    assert_eq!(dev_item["alias"], "主力 PC");
    assert_eq!(dev_item["upload_bytes"], 10_491_456);
    assert!(
        dev_item["night_upload_bytes"]
            .as_u64()
            .expect("night_upload_bytes")
            >= 6_291_456
    );

    let (dev_det_status, _, dev_det_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/devices/192.168.1.150/detail?range=7d",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(dev_det_status, StatusCode::OK);
    let profile_arr = dev_det_body["data"]["hourly_profile"]
        .as_array()
        .expect("24h profile");
    assert_eq!(profile_arr.len(), 24);
    assert_eq!(profile_arr[0]["is_night"], false);
    assert_eq!(profile_arr[2]["is_night"], true);

    // 5. 校验订阅与节点账单：ytoo 为纯 tunnel 流量，mesl / local 为纯 client 流量
    let (prov_status, _, prov_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/providers?range=24h",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(prov_status, StatusCode::OK);
    let provs = prov_body["data"]["providers"]
        .as_array()
        .expect("providers array");
    let ytoo = provs
        .iter()
        .find(|item| item["provider_name"] == "ytoo")
        .expect("应包含 ytoo 订阅");
    assert_eq!(ytoo["client_bytes"], 0);
    assert_eq!(ytoo["tunnel_bytes"], 7_700_000);
    assert_eq!(ytoo["total_bytes"], 7_700_000);

    let mesl = provs
        .iter()
        .find(|item| item["provider_name"] == "mesl")
        .expect("应包含 mesl 订阅");
    assert_eq!(mesl["client_bytes"], 12_300_000);
    assert_eq!(mesl["tunnel_bytes"], 0);

    let (nodes_status, _, nodes_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/nodes?provider=ytoo&node=&range=7d",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(nodes_status, StatusCode::OK);
    assert_eq!(nodes_body["data"]["items"][0]["provider_name"], "ytoo");
    assert_eq!(
        nodes_body["data"]["top_domains"][0]["conn_kind"],
        "tunnel"
    );
}

#[tokio::test]
async fn alerts_resolution_domain_trust_linkage_and_settings_update() {
    let ctx = TestContext::new("http://127.0.0.1:9");
    let cookie = ctx.login_and_get_cookie().await;

    let now_ts = Utc::now().timestamp();
    let cur_hour_ts = now_ts - now_ts.rem_euclid(3600);

    {
        let mut conn = ctx
            .state
            .storage
            .open_write_conn()
            .expect("打开写连接失败");
        conn.execute(
            "UPDATE app_settings SET value = ?1 WHERE key = ?2",
            params![(now_ts - 3600).to_string(), SETTING_ALERT_WARMUP_UNTIL_TS],
        )
        .expect("结束学习期失败");

        for host in ["alert-a.bad.example", "alert-b.bad.example"] {
            conn.execute(
                "INSERT INTO domain_profiles (host, first_seen_at, last_seen_at, first_source_ip, trust_status, note, updated_at)
                 VALUES (?1, ?2, ?2, '192.168.1.150', 'unknown', '', ?2)",
                params![host, now_ts - 120],
            )
            .expect("插入新域名失败");
            conn.execute(
                "INSERT INTO hourly_stats (hour_ts, conn_kind, source_ip, host, provider_name, node_name, req_count, upload_bytes, download_bytes)
                 VALUES (?1, 'client', '192.168.1.150', ?2, 'local', 'Webshare-USA', 5, 7340032, 2048)",
                params![cur_hour_ts, host],
            )
            .expect("插入超阈值上传流量失败");
        }

        let tx = conn.transaction().expect("开启事务失败");
        let triggered = evaluate_uploaded_hosts_in_tx(
            &tx,
            &[
                "alert-a.bad.example".to_string(),
                "alert-b.bad.example".to_string(),
            ],
            now_ts,
        )
        .expect("评估告警失败");
        assert_eq!(triggered, 2);
        tx.commit().expect("提交告警事务失败");
    }

    let (list_status, _, list_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/alerts?status=open",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(list_status, StatusCode::OK);
    assert_eq!(list_body["data"]["open_count"], 2);

    // 在域名档案接口标记 alert-a.bad.example 为 trusted，必须自动联动关闭其 open 告警
    let (prof_status, _, prof_body) = ctx
        .send_json(
            Method::PATCH,
            "/api/v1/domains/alert-a.bad.example/profile",
            Some(&cookie),
            None,
            Some(json!({ "trust_status": "trusted", "note": "自有备份域名" })),
        )
        .await;
    assert_eq!(prof_status, StatusCode::OK);
    assert_eq!(prof_body["data"]["trust_status"], "trusted");
    assert_eq!(prof_body["data"]["resolved_alerts"], 1);

    let (_, _, open_after_trust) = ctx
        .send_json(
            Method::GET,
            "/api/v1/alerts?status=open",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(open_after_trust["data"]["open_count"], 1);
    let remaining_id = open_after_trust["data"]["items"][0]["id"]
        .as_i64()
        .expect("提取剩余告警 ID");

    // 处置剩余告警并联动标记域名为 suspicious
    let (patch_alert_status, _, patch_alert_body) = ctx
        .send_json(
            Method::PATCH,
            &format!("/api/v1/alerts/{remaining_id}"),
            Some(&cookie),
            None,
            Some(json!({ "status": "resolved", "trust_status": "suspicious" })),
        )
        .await;
    assert_eq!(patch_alert_status, StatusCode::OK);
    assert_eq!(patch_alert_body["data"]["status"], "resolved");
    assert_eq!(patch_alert_body["data"]["host"], "alert-b.bad.example");

    let (_, _, all_alerts_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/alerts?status=all",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(all_alerts_body["data"]["open_count"], 0);
    assert_eq!(
        all_alerts_body["data"]["items"]
            .as_array()
            .expect("all alerts")
            .len(),
        2
    );

    // 校验设置读写与立即结束学习期
    let (put_set_status, _, put_set_body) = ctx
        .send_json(
            Method::PUT,
            "/api/v1/settings",
            Some(&cookie),
            None,
            Some(json!({
                "alert_new_domain_window_hours": 72,
                "alert_upload_threshold_bytes": 2097152,
                "end_warmup_now": true,
                "retention_days": 90,
                "max_db_size_mb": 4096
            })),
        )
        .await;
    assert_eq!(put_set_status, StatusCode::OK);
    assert_eq!(put_set_body["data"]["alert_new_domain_window_hours"], 72);
    assert_eq!(
        put_set_body["data"]["alert_upload_threshold_bytes"],
        2_097_152
    );
    assert_eq!(put_set_body["data"]["warmup_remaining_secs"], 0);
    assert_eq!(put_set_body["data"]["retention_days"], 90);
    assert_eq!(put_set_body["data"]["max_db_size_mb"], 4096);
}

#[tokio::test]
async fn live_disconnect_agent_sockets_backfill_and_static_spa_fallback() {
    // 启动进程内本地环回 Mock 服务验证断连调用链（绝不连接真实路由器）
    let closed_records: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let closed_clone = closed_records.clone();
    let mock_mihomo = Router::new().route(
        "/connections/{id}",
        delete(move |Path(conn_id): Path<String>| {
            let store = closed_clone.clone();
            async move {
                store.lock().await.push(conn_id);
                StatusCode::NO_CONTENT
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定本地 Mock 端口失败");
    let mock_addr = listener.local_addr().expect("获取本地端口失败");
    let mock_server = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_mihomo).await;
    });

    let ctx = TestContext::new(&format!("http://{mock_addr}"));
    let cookie = ctx.login_and_get_cookie().await;
    let now_ts = Utc::now().timestamp();

    ctx.state.collector_state.update_connections_snapshot(
        now_ts,
        2048,
        8192,
        1024,
        4096,
        vec![
            LiveConnectionItem {
                conn_id: "live-evil-1".to_string(),
                conn_kind: ConnKind::Client,
                source_ip: "192.168.1.150".to_string(),
                source_port: 55100,
                host: "evil.c2.example".to_string(),
                dst_ip: "198.51.100.8".to_string(),
                dst_port: 443,
                network: "tcp".to_string(),
                rule: "Match".to_string(),
                rule_payload: String::new(),
                group_name: "PROXY".to_string(),
                node_name: "Webshare-USA".to_string(),
                provider_name: "local".to_string(),
                chains: vec!["Webshare-USA".to_string(), "PROXY".to_string()],
                upload_bytes: 50_000,
                download_bytes: 1_200,
                upload_speed_bps: 1024,
                download_speed_bps: 128,
                started_at: now_ts - 10,
                process_name: None,
                process_path: None,
            },
            LiveConnectionItem {
                conn_id: "live-good-2".to_string(),
                conn_kind: ConnKind::Client,
                source_ip: "192.168.1.150".to_string(),
                source_port: 55101,
                host: "docs.rs".to_string(),
                dst_ip: "13.224.0.1".to_string(),
                dst_port: 443,
                network: "tcp".to_string(),
                rule: "DomainSuffix".to_string(),
                rule_payload: "docs.rs".to_string(),
                group_name: "PROXY".to_string(),
                node_name: "Webshare-USA".to_string(),
                provider_name: "local".to_string(),
                chains: vec!["Webshare-USA".to_string(), "PROXY".to_string()],
                upload_bytes: 1_500,
                download_bytes: 90_000,
                upload_speed_bps: 0,
                download_speed_bps: 4096,
                started_at: now_ts - 2,
                process_name: None,
                process_path: None,
            },
            LiveConnectionItem {
                conn_id: "live-tunnel-3".to_string(),
                conn_kind: ConnKind::Tunnel,
                source_ip: String::new(),
                source_port: 0,
                host: "8.8.8.8".to_string(),
                dst_ip: "8.8.8.8".to_string(),
                dst_port: 443,
                network: "tcp".to_string(),
                rule: String::new(),
                rule_payload: String::new(),
                group_name: "Jump".to_string(),
                node_name: "🇭🇰 香港 04".to_string(),
                provider_name: "mesl".to_string(),
                chains: vec![
                    "🇭🇰 香港 04".to_string(),
                    "HongKong".to_string(),
                    "Jump".to_string(),
                ],
                upload_bytes: 52_000,
                download_bytes: 92_000,
                upload_speed_bps: 1024,
                download_speed_bps: 4096,
                started_at: now_ts - 10,
                process_name: None,
                process_path: None,
            },
        ],
    );

    let (live_status, _, live_client_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/live/connections?kind=client",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(live_status, StatusCode::OK);
    assert_eq!(
        live_client_body["data"]["items"]
            .as_array()
            .expect("client items")
            .len(),
        2
    );

    // 校验首屏 3D 地球实时飞线聚合接口（仅聚合公网可解析 GeoIP 的 client 连接）
    let (globe_status, _, globe_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/live/globe",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(globe_status, StatusCode::OK);
    assert_eq!(globe_body["code"], 0);
    assert_eq!(globe_body["data"]["active_client_count"], 2);
    let globe_routes = globe_body["data"]["routes"]
        .as_array()
        .expect("globe routes array");
    assert!(
        globe_routes
            .iter()
            .any(|item| item["target_code"] == "US" && item["top_host"] == "docs.rs"),
        "globe 航线应包含 13.224.0.1 解析出的美国落点: {globe_routes:?}"
    );

    // 按域名批量断连
    let (disc_host_status, _, disc_host_body) = ctx
        .send_json(
            Method::POST,
            "/api/v1/live/disconnect-host",
            Some(&cookie),
            None,
            Some(json!({ "host": "evil.c2.example" })),
        )
        .await;
    assert_eq!(disc_host_status, StatusCode::OK);
    assert_eq!(disc_host_body["data"]["disconnected"], 1);

    // 按 conn_id 单条断连
    let (disc_one_status, _, disc_one_body) = ctx
        .send_json(
            Method::DELETE,
            "/api/v1/live/connections/live-good-2",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(disc_one_status, StatusCode::OK);
    assert_eq!(disc_one_body["data"]["disconnected"], 1);
    assert_eq!(
        *closed_records.lock().await,
        vec!["live-evil-1".to_string(), "live-good-2".to_string()]
    );

    // 插入一条待回填进程名的历史连接日志，验证二期 Agent Bearer Token 接口
    {
        let conn = ctx
            .state
            .storage
            .open_write_conn()
            .expect("打开写连接失败");
        conn.execute(
            "INSERT INTO connection_logs (
                 conn_id, conn_kind, capture_source, source_ip, source_port,
                 host, dst_ip, dst_port, network, rule, rule_payload,
                 group_name, node_name, provider_name,
                 upload_bytes, download_bytes, started_at, closed_at
             ) VALUES (
                 'agent-log-1', 'client', 'ws_conn', '192.168.1.150', 61234,
                 'agent-target.example', '198.51.100.42', 443, 'tcp', 'Match', '',
                 'PROXY', 'Webshare-USA', 'local',
                 4096, 8192, ?1, ?2
             )",
            params![now_ts - 20, now_ts - 5],
        )
        .expect("插入待回填连接日志失败");
    }

    let (unauth_agent_status, _, unauth_agent_body) = ctx
        .send_json(
            Method::POST,
            "/api/v1/agent/sockets",
            None,
            Some("Bearer invalid-token"),
            Some(json!({ "source_ip": "192.168.1.150", "items": [] })),
        )
        .await;
    assert_eq!(unauth_agent_status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauth_agent_body["code"], 40100);

    let (agent_status, _, agent_body) = ctx
        .send_json(
            Method::POST,
            "/api/v1/agent/sockets",
            None,
            Some("Bearer unit-test-secret-pwd"),
            Some(json!({
                "source_ip": "192.168.1.150",
                "items": [{
                    "source_port": 61234,
                    "dst_ip": "198.51.100.42",
                    "dst_port": 443,
                    "process_name": "chrome.exe",
                    "process_path": "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
                    "ts": now_ts - 17
                }]
            })),
        )
        .await;
    assert_eq!(agent_status, StatusCode::OK);
    assert_eq!(agent_body["data"]["matched"], 1);

    let (_, _, target_detail) = ctx
        .send_json(
            Method::GET,
            "/api/v1/domains/agent-target.example/detail?range=7d",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(
        target_detail["data"]["recent_connections"][0]["process_name"],
        "chrome.exe"
    );

    // 非 /api/ 前端 SPA 路由无需 Cookie 即可回退返回 index.html 或文本提示
    let spa_req = Request::builder()
        .method(Method::GET)
        .uri("/domains")
        .body(Body::empty())
        .expect("构造 SPA 请求失败");
    let spa_resp = ctx
        .router
        .clone()
        .oneshot(spa_req)
        .await
        .expect("SPA 路由执行失败");
    assert_eq!(spa_resp.status(), StatusCode::OK);
    assert_eq!(
        spa_resp
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|val| val.to_str().ok()),
        Some("no-cache")
    );

    // 未知 /api/v1/* 路径返回 JSON 404 而非 HTML
    let (not_found_status, _, not_found_body) = ctx
        .send_json(
            Method::GET,
            "/api/v1/does-not-exist",
            Some(&cookie),
            None,
            None,
        )
        .await;
    assert_eq!(not_found_status, StatusCode::NOT_FOUND);
    assert_eq!(not_found_body["code"], 40000);

    mock_server.abort();
}
