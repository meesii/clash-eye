import { memo, useCallback, useEffect, useMemo, useRef, useState, type PointerEvent } from 'react';
import { ArrowRight, Compass, Pause, Play } from 'lucide-react';
import { CountryFlag } from '@/components/country-flag';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { HoverTooltip } from '@/components/ui/tooltip';
import { usePageVisible } from '@/hooks/use-page-visible';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import { get_globe_land_points } from '@/lib/globe-land-points';
import StyleUtils from '@/lib/utils';
import type { LiveGlobeData, LiveGlobeRouteItem } from '@/lib/types';

const { cn } = StyleUtils;

const GLOBE_CACHE_PATH = '/live/globe';
// 默认视角聚焦北太平洋环带（左半球中国/香港/东南亚，右半球美国硅谷/北美，跨洋两段跳板弧线完整横跨正面）
const DEFAULT_YAW = (-166 * Math.PI) / 180;
const DEFAULT_PITCH = (22 * Math.PI) / 180;
const CAMERA_DIST = 3.35;
const ARC_STEPS = 28;

interface Vec3 {
    x: number;
    y: number;
    z: number;
}

interface PreparedLeg {
    samples: Float32Array; // length = (ARC_STEPS + 1) * 3, pre-elevated 3D coords
}

interface PreparedRoute {
    raw: LiveGlobeRouteItem;
    target_vec: Vec3;
    relay_vec: Vec3 | null;
    legs: PreparedLeg[];
    total_speed_bps: number;
    up_particles: number;
    down_particles: number;
    up_speed_factor: number;
    down_speed_factor: number;
}

interface ScreenBeacon {
    route: LiveGlobeRouteItem;
    sx: number;
    sy: number;
    depth: number;
}

function lon_lat_to_vec3(lon_deg: number, lat_deg: number): Vec3 {
    const lon = (lon_deg * Math.PI) / 180;
    const lat = (lat_deg * Math.PI) / 180;
    const cos_lat = Math.cos(lat);
    return {
        x: cos_lat * Math.sin(lon),
        y: Math.sin(lat),
        z: cos_lat * Math.cos(lon),
    };
}

/**
 * 计算两点间球面大圆插值（SLERP）并按正弦抛物线抬升高度，生成三维空中飞线采样点。
 * @param start 起点单位球向量。
 * @param end 终点单位球向量。
 * @param min_alt 最低弧高比例。
 * @param max_alt 最高弧高比例。
 * @returns 长度为 `(ARC_STEPS + 1) * 3` 的三维坐标数组。
 */
function build_elevated_arc(start: Vec3, end: Vec3, min_alt: number, max_alt: number): Float32Array {
    const dot = Math.max(-0.9999, Math.min(0.9999, start.x * end.x + start.y * end.y + start.z * end.z));
    const omega = Math.acos(dot);
    const sin_omega = Math.sin(omega);
    const dist_ratio = Math.min(1, omega / Math.PI);
    const peak_alt = min_alt + (max_alt - min_alt) * Math.pow(dist_ratio, 0.72);

    const out = new Float32Array((ARC_STEPS + 1) * 3);
    for (let step = 0; step <= ARC_STEPS; step += 1) {
        const progress = step / ARC_STEPS;
        let ux: number;
        let uy: number;
        let uz: number;

        if (sin_omega < 0.001) {
            ux = start.x + (end.x - start.x) * progress;
            uy = start.y + (end.y - start.y) * progress;
            uz = start.z + (end.z - start.z) * progress;
        } else {
            const w1 = Math.sin((1 - progress) * omega) / sin_omega;
            const w2 = Math.sin(progress * omega) / sin_omega;
            ux = start.x * w1 + end.x * w2;
            uy = start.y * w1 + end.y * w2;
            uz = start.z * w1 + end.z * w2;
        }

        const inv_len = 1 / Math.max(1e-6, Math.hypot(ux, uy, uz));
        const elev = 1 + peak_alt * Math.sin(Math.PI * progress);
        const scale = inv_len * elev;

        out[step * 3] = ux * scale;
        out[step * 3 + 1] = uy * scale;
        out[step * 3 + 2] = uz * scale;
    }
    return out;
}

/**
 * 预生成经纬网格线圈，用于强化海洋区域的球体空间曲率感。
 * @returns 经纬线三维采样段集合。
 */
function build_graticule_rings(): Float32Array[] {
    const rings: Float32Array[] = [];
    const segs = 72;
    for (const lat_deg of [-30, 0, 30, 60]) {
        const lat = (lat_deg * Math.PI) / 180;
        const cos_lat = Math.cos(lat);
        const sin_lat = Math.sin(lat);
        const arr = new Float32Array((segs + 1) * 3);
        for (let idx = 0; idx <= segs; idx += 1) {
            const lon = (idx / segs) * Math.PI * 2;
            arr[idx * 3] = cos_lat * Math.sin(lon);
            arr[idx * 3 + 1] = sin_lat;
            arr[idx * 3 + 2] = cos_lat * Math.cos(lon);
        }
        rings.push(arr);
    }
    for (let lon_deg = 0; lon_deg < 180; lon_deg += 45) {
        const lon = (lon_deg * Math.PI) / 180;
        const sin_lon = Math.sin(lon);
        const cos_lon = Math.cos(lon);
        const arr = new Float32Array((segs + 1) * 3);
        for (let idx = 0; idx <= segs; idx += 1) {
            const angle = (idx / segs) * Math.PI * 2;
            const cos_a = Math.cos(angle);
            arr[idx * 3] = cos_a * sin_lon;
            arr[idx * 3 + 1] = Math.sin(angle);
            arr[idx * 3 + 2] = cos_a * cos_lon;
        }
        rings.push(arr);
    }
    return rings;
}

const GRATICULE_RINGS = build_graticule_rings();

interface LiveGlobeCardProps {
    on_open_live_filtered: (filter_keyword?: string) => void;
}

/**
 * 首屏 3D 极简点阵地球与两段式跨洋跳板飞线卡片：
 * 基于 Natural Earth 斐波那契球面点阵与三维大圆弧投影，实时呈现「内网网关 -> 香港/海外跳板 -> 全球落点」的上下行脉冲动态。
 * @param props 点击落点或查看全部按钮跳转实时连接页面的回调。
 * @returns 3D 实时态势卡片组件。
 */
export const LiveGlobeCard = memo(function LiveGlobeCard({ on_open_live_filtered }: LiveGlobeCardProps) {
    const page_visible = usePageVisible();
    const [globe_data, set_globe_data] = useState<LiveGlobeData | null>(() => {
        return ApiClient.peek_cache<LiveGlobeData>(GLOBE_CACHE_PATH);
    });
    const [auto_rotate, set_auto_rotate] = useState(true);
    const [resetting_feedback, set_resetting_feedback] = useState(false);
    const [hovered_route, set_hovered_route] = useState<LiveGlobeRouteItem | null>(null);

    const stage_ref = useRef<HTMLDivElement | null>(null);
    const canvas_ref = useRef<HTMLCanvasElement | null>(null);
    const size_ref = useRef<{ width: number; height: number }>({ width: 480, height: 340 });

    const yaw_ref = useRef(DEFAULT_YAW);
    const pitch_ref = useRef(DEFAULT_PITCH);
    const vel_yaw_ref = useRef(0);
    const vel_pitch_ref = useRef(0);
    const zoom_ref = useRef(1.0);
    const resetting_camera_ref = useRef(false);
    const reset_feedback_timer_ref = useRef<number | null>(null);
    const dragging_ref = useRef(false);
    const drag_moved_ref = useRef(false);
    const last_ptr_ref = useRef<{ x: number; y: number }>({ x: 0, y: 0 });

    const auto_rotate_ref = useRef(auto_rotate);
    auto_rotate_ref.current = auto_rotate;
    const hovered_key_ref = useRef<string | null>(null);
    const beacons_ref = useRef<ScreenBeacon[]>([]);

    const fetch_globe = useCallback(async (signal?: AbortSignal) => {
        const result = await ApiClient.get_live_globe(signal);
        if (signal?.aborted) {
            return;
        }
        if (result.code === 0 && result.data) {
            set_globe_data(result.data);
        }
    }, []);

    useEffect(() => {
        if (!page_visible) {
            return;
        }
        const controller = new AbortController();
        void fetch_globe(controller.signal);
        const timer = window.setInterval(() => {
            void fetch_globe();
        }, 2500);
        return () => {
            controller.abort();
            window.clearInterval(timer);
        };
    }, [fetch_globe, page_visible]);

    const prepared = useMemo(() => {
        const home_lon = globe_data?.home_lon ?? 118.58;
        const home_lat = globe_data?.home_lat ?? 25.42;
        const home_vec = lon_lat_to_vec3(home_lon, home_lat);
        const relay_hubs = new Map<string, { label: string; vec: Vec3 }>();

        const routes: PreparedRoute[] = (globe_data?.routes || []).map((item, index) => {
            const target_vec = lon_lat_to_vec3(item.target_lon, item.target_lat);
            let relay_vec: Vec3 | null = null;
            const legs: PreparedLeg[] = [];

            if (item.relay_lon !== null && item.relay_lat !== null && item.relay_label) {
                relay_vec = lon_lat_to_vec3(item.relay_lon, item.relay_lat);
                const hub_key = `${item.relay_lon.toFixed(1)},${item.relay_lat.toFixed(1)}`;
                if (!relay_hubs.has(hub_key)) {
                    relay_hubs.set(hub_key, { label: item.relay_label, vec: relay_vec });
                }
                legs.push({ samples: build_elevated_arc(home_vec, relay_vec, 0.04, 0.1) });
                legs.push({ samples: build_elevated_arc(relay_vec, target_vec, 0.08, 0.24) });
            } else {
                const is_direct = item.route_mode === 'direct';
                legs.push({
                    samples: build_elevated_arc(
                        home_vec,
                        target_vec,
                        is_direct ? 0.035 : 0.06,
                        is_direct ? 0.11 : 0.22,
                    ),
                });
            }

            const total_speed_bps = item.upload_speed_bps + item.download_speed_bps;
            const up_particles =
                item.upload_speed_bps > 262144
                    ? 3
                    : item.upload_speed_bps > 8192
                      ? 2
                      : item.upload_speed_bps > 0
                        ? 1
                        : index < 2
                          ? 1
                          : 0;
            const down_particles =
                item.download_speed_bps > 524288
                    ? 3
                    : item.download_speed_bps > 16384
                      ? 2
                      : item.download_speed_bps > 0
                        ? 1
                        : 0;

            const up_speed_factor =
                item.upload_speed_bps > 0
                    ? 0.28 + Math.min(0.55, Math.log10(item.upload_speed_bps + 10) * 0.085)
                    : 0.14;
            const down_speed_factor =
                item.download_speed_bps > 0
                    ? 0.26 + Math.min(0.55, Math.log10(item.download_speed_bps + 10) * 0.085)
                    : 0.16;

            return {
                raw: item,
                target_vec,
                relay_vec,
                legs,
                total_speed_bps,
                up_particles,
                down_particles,
                up_speed_factor,
                down_speed_factor,
            };
        });

        return {
            home_vec,
            relay_hubs: Array.from(relay_hubs.values()),
            routes,
        };
    }, [globe_data]);

    const prepared_ref = useRef(prepared);
    prepared_ref.current = prepared;

    useEffect(() => {
        const stage = stage_ref.current;
        const canvas = canvas_ref.current;
        if (!stage || !canvas) {
            return;
        }

        const sync_canvas_size = () => {
            const rect = stage.getBoundingClientRect();
            const width = Math.max(240, Math.floor(rect.width));
            const height = Math.max(220, Math.floor(rect.height));
            size_ref.current = { width, height };
            const dpr = Math.min(window.devicePixelRatio || 1, 2);
            canvas.width = Math.floor(width * dpr);
            canvas.height = Math.floor(height * dpr);
        };
        sync_canvas_size();

        const observer = new ResizeObserver(() => {
            sync_canvas_size();
        });
        observer.observe(stage);

        const handle_wheel = (event: WheelEvent) => {
            event.preventDefault();
            resetting_camera_ref.current = false;
            const delta = event.deltaY > 0 ? -0.06 : 0.06;
            zoom_ref.current = Math.max(0.82, Math.min(1.48, zoom_ref.current + delta));
        };
        canvas.addEventListener('wheel', handle_wheel, { passive: false });

        return () => {
            observer.disconnect();
            canvas.removeEventListener('wheel', handle_wheel);
            if (reset_feedback_timer_ref.current !== null) {
                window.clearTimeout(reset_feedback_timer_ref.current);
            }
        };
    }, []);

    useEffect(() => {
        if (!page_visible) {
            return;
        }
        const canvas = canvas_ref.current;
        if (!canvas) {
            return;
        }
        const ctx = canvas.getContext('2d');
        if (!ctx) {
            return;
        }

        const land_points = get_globe_land_points();
        const land_count = Math.floor(land_points.length / 3);
        let raf_id = 0;
        let prev_ms = performance.now();

        const render_frame = (now_ms: number) => {
            const dt = Math.min(0.05, (now_ms - prev_ms) / 1000);
            prev_ms = now_ms;
            const time_sec = now_ms / 1000;

            if (!dragging_ref.current) {
                if (resetting_camera_ref.current) {
                    const diff_yaw = Math.atan2(
                        Math.sin(DEFAULT_YAW - yaw_ref.current),
                        Math.cos(DEFAULT_YAW - yaw_ref.current),
                    );
                    const diff_pitch = DEFAULT_PITCH - pitch_ref.current;
                    const diff_zoom = 1.0 - zoom_ref.current;
                    const ease = Math.min(1, dt * 14);
                    yaw_ref.current += diff_yaw * ease;
                    pitch_ref.current += diff_pitch * ease;
                    zoom_ref.current += diff_zoom * ease;
                    if (
                        Math.abs(diff_yaw) < 0.002 &&
                        Math.abs(diff_pitch) < 0.002 &&
                        Math.abs(diff_zoom) < 0.002
                    ) {
                        yaw_ref.current = DEFAULT_YAW;
                        pitch_ref.current = DEFAULT_PITCH;
                        zoom_ref.current = 1.0;
                        resetting_camera_ref.current = false;
                    }
                } else if (
                    Math.abs(vel_yaw_ref.current) > 0.00005 ||
                    Math.abs(vel_pitch_ref.current) > 0.00005
                ) {
                    yaw_ref.current += vel_yaw_ref.current;
                    pitch_ref.current = Math.max(
                        -1.1,
                        Math.min(1.1, pitch_ref.current + vel_pitch_ref.current),
                    );
                    vel_yaw_ref.current *= 0.92;
                    vel_pitch_ref.current *= 0.92;
                } else if (auto_rotate_ref.current && hovered_key_ref.current === null) {
                    yaw_ref.current -= dt * 0.095;
                }
            }

            const { width, height } = size_ref.current;
            const dpr = Math.min(window.devicePixelRatio || 1, 2);
            ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
            ctx.clearRect(0, 0, width, height);

            const is_dark = document.documentElement.classList.contains('dark');
            const center_x = width * 0.5;
            const center_y = height * 0.52;
            const base_radius = Math.min(width, height) * 0.41 * zoom_ref.current;

            const cos_yaw = Math.cos(yaw_ref.current);
            const sin_yaw = Math.sin(yaw_ref.current);
            const cos_pitch = Math.cos(pitch_ref.current);
            const sin_pitch = Math.sin(pitch_ref.current);

            const project = (vx: number, vy: number, vz: number) => {
                const x1 = vx * cos_yaw + vz * sin_yaw;
                const z1 = -vx * sin_yaw + vz * cos_yaw;
                const y2 = vy * cos_pitch - z1 * sin_pitch;
                const z2 = vy * sin_pitch + z1 * cos_pitch;
                const persp = CAMERA_DIST / Math.max(0.8, CAMERA_DIST - z2);
                return {
                    sx: center_x + x1 * base_radius * persp,
                    sy: center_y - y2 * base_radius * persp,
                    z: z2,
                    persp,
                };
            };

            // 1. 球体体积底色与边缘大气光晕
            const sphere_grad = ctx.createRadialGradient(
                center_x - base_radius * 0.28,
                center_y - base_radius * 0.28,
                base_radius * 0.1,
                center_x,
                center_y,
                base_radius * 1.04,
            );
            if (is_dark) {
                sphere_grad.addColorStop(0, 'rgba(39, 39, 42, 0.26)');
                sphere_grad.addColorStop(0.75, 'rgba(15, 15, 18, 0.42)');
                sphere_grad.addColorStop(1, 'rgba(250, 250, 250, 0.08)');
            } else {
                sphere_grad.addColorStop(0, 'rgba(255, 255, 255, 0.95)');
                sphere_grad.addColorStop(0.78, 'rgba(244, 244, 245, 0.72)');
                sphere_grad.addColorStop(1, 'rgba(24, 24, 27, 0.07)');
            }
            ctx.beginPath();
            ctx.arc(center_x, center_y, base_radius, 0, Math.PI * 2);
            ctx.fillStyle = sphere_grad;
            ctx.fill();
            ctx.lineWidth = 1;
            ctx.strokeStyle = is_dark ? 'rgba(250, 250, 250, 0.14)' : 'rgba(24, 24, 27, 0.12)';
            ctx.stroke();

            // 2. 极细经纬参考线圈（仅正面可见段）
            ctx.beginPath();
            for (const ring of GRATICULE_RINGS) {
                const ring_pts = Math.floor(ring.length / 3);
                let pen_down = false;
                for (let idx = 0; idx < ring_pts; idx += 1) {
                    const pt = project(ring[idx * 3], ring[idx * 3 + 1], ring[idx * 3 + 2]);
                    if (pt.z >= -0.02) {
                        if (!pen_down) {
                            ctx.moveTo(pt.sx, pt.sy);
                            pen_down = true;
                        } else {
                            ctx.lineTo(pt.sx, pt.sy);
                        }
                    } else {
                        pen_down = false;
                    }
                }
            }
            ctx.lineWidth = 0.65;
            ctx.strokeStyle = is_dark ? 'rgba(255, 255, 255, 0.045)' : 'rgba(24, 24, 27, 0.045)';
            ctx.stroke();

            // 3. 全球大陆点阵分 4 档深度批量绘制（背面透视微点 + 正面远/中/近三档微点，单帧仅 4 次 fill 调用）
            const bucket_back = new Path2D();
            const bucket_rim = new Path2D();
            const bucket_mid = new Path2D();
            const bucket_front = new Path2D();

            for (let idx = 0; idx < land_count; idx += 1) {
                const pt = project(
                    land_points[idx * 3],
                    land_points[idx * 3 + 1],
                    land_points[idx * 3 + 2],
                );
                if (pt.z < -0.05) {
                    bucket_back.rect(pt.sx - 0.55, pt.sy - 0.55, 1.1, 1.1);
                } else if (pt.z < 0.32) {
                    bucket_rim.rect(pt.sx - 0.75, pt.sy - 0.75, 1.5, 1.5);
                } else if (pt.z < 0.68) {
                    bucket_mid.rect(pt.sx - 0.95, pt.sy - 0.95, 1.9, 1.9);
                } else {
                    bucket_front.rect(pt.sx - 1.1, pt.sy - 1.1, 2.2, 2.2);
                }
            }

            ctx.fillStyle = is_dark ? 'rgba(161, 161, 170, 0.07)' : 'rgba(113, 113, 122, 0.08)';
            ctx.fill(bucket_back);
            ctx.fillStyle = is_dark ? 'rgba(161, 161, 170, 0.22)' : 'rgba(82, 82, 91, 0.22)';
            ctx.fill(bucket_rim);
            ctx.fillStyle = is_dark ? 'rgba(212, 212, 216, 0.42)' : 'rgba(39, 39, 42, 0.38)';
            ctx.fill(bucket_mid);
            ctx.fillStyle = is_dark ? 'rgba(244, 244, 245, 0.66)' : 'rgba(24, 24, 27, 0.58)';
            ctx.fill(bucket_front);

            const scene = prepared_ref.current;
            const active_hover_key = hovered_key_ref.current;
            const next_beacons: ScreenBeacon[] = [];
            const placed_labels: Array<{ x: number; y: number }> = [];

            // 4. 绘制三维高空航线与上下行流动脉冲粒子
            for (let r_idx = 0; r_idx < scene.routes.length; r_idx += 1) {
                const route = scene.routes[r_idx];
                const is_hovered = active_hover_key === route.raw.route_key;
                const dimmed = active_hover_key !== null && !is_hovered;
                const is_active_flow = route.total_speed_bps > 0;
                const is_chain = route.raw.route_mode === 'chain';

                const base_alpha = dimmed
                    ? 0.09
                    : is_hovered
                      ? 0.95
                      : is_active_flow
                        ? 0.58
                        : 0.22;

                const stroke_rgb = is_chain
                    ? is_dark
                        ? `rgba(250, 250, 250, ${base_alpha})`
                        : `rgba(9, 9, 11, ${base_alpha})`
                    : route.raw.route_mode === 'direct'
                      ? is_dark
                          ? `rgba(52, 211, 153, ${base_alpha * 0.9})`
                          : `rgba(5, 150, 105, ${base_alpha * 0.85})`
                      : is_dark
                        ? `rgba(212, 212, 216, ${base_alpha * 0.9})`
                        : `rgba(63, 63, 70, ${base_alpha * 0.9})`;

                for (let leg_idx = 0; leg_idx < route.legs.length; leg_idx += 1) {
                    const samples = route.legs[leg_idx].samples;
                    ctx.beginPath();
                    let pen_down = false;
                    for (let step = 0; step <= ARC_STEPS; step += 1) {
                        const pt = project(
                            samples[step * 3],
                            samples[step * 3 + 1],
                            samples[step * 3 + 2],
                        );
                        // 高空抬升弧线在地平线边缘可见范围略大于球面点
                        if (pt.z >= -0.22) {
                            if (!pen_down) {
                                ctx.moveTo(pt.sx, pt.sy);
                                pen_down = true;
                            } else {
                                ctx.lineTo(pt.sx, pt.sy);
                            }
                        } else {
                            pen_down = false;
                        }
                    }
                    ctx.lineWidth = is_hovered ? 2.0 : is_active_flow ? 1.35 : 0.9;
                    if (!is_active_flow && !is_hovered) {
                        ctx.setLineDash([2.5, 3]);
                    } else {
                        ctx.setLineDash([]);
                    }
                    ctx.strokeStyle = stroke_rgb;
                    ctx.stroke();
                    ctx.setLineDash([]);

                    if (dimmed) {
                        continue;
                    }

                    // 4a. 上传外传脉冲（Home -> Relay -> Target 正向发射高对比彗星点）
                    for (let p_idx = 0; p_idx < route.up_particles; p_idx += 1) {
                        const phase =
                            (time_sec * route.up_speed_factor +
                                p_idx / Math.max(1, route.up_particles) +
                                r_idx * 0.17 -
                                leg_idx * 0.35) %
                            1;
                        const head_pos = phase < 0 ? phase + 1 : phase;
                        draw_arc_comet(
                            ctx,
                            samples,
                            head_pos,
                            1,
                            project,
                            is_dark ? '255, 255, 255' : '9, 9, 11',
                            route.raw.upload_speed_bps > 0 ? 2.4 : 1.6,
                        );
                    }

                    // 4b. 下载回流流光（Target -> Relay -> Home 反向汇聚柔和青银光点）
                    for (let p_idx = 0; p_idx < route.down_particles; p_idx += 1) {
                        const phase =
                            (time_sec * route.down_speed_factor +
                                p_idx / Math.max(1, route.down_particles) +
                                r_idx * 0.29 +
                                leg_idx * 0.35) %
                            1;
                        const head_pos = 1 - (phase < 0 ? phase + 1 : phase);
                        draw_arc_comet(
                            ctx,
                            samples,
                            head_pos,
                            -1,
                            project,
                            is_dark ? '56, 189, 248' : '2, 132, 199',
                            2.1,
                        );
                    }
                }

                // 5. 目标落点锚标与动态呼吸波纹
                const target_pt = project(route.target_vec.x, route.target_vec.y, route.target_vec.z);
                if (target_pt.z >= -0.05) {
                    next_beacons.push({
                        route: route.raw,
                        sx: target_pt.sx,
                        sy: target_pt.sy,
                        depth: target_pt.z,
                    });

                    const dot_r = is_hovered ? 4.4 : is_active_flow ? 3.2 : 2.3;
                    if (is_active_flow || is_hovered) {
                        const wave = (time_sec * 0.9 + r_idx * 0.31) % 1;
                        const ring_r = dot_r + wave * 10;
                        ctx.beginPath();
                        ctx.arc(target_pt.sx, target_pt.sy, ring_r, 0, Math.PI * 2);
                        ctx.lineWidth = 1;
                        ctx.strokeStyle = is_dark
                            ? `rgba(250, 250, 250, ${(1 - wave) * 0.45})`
                            : `rgba(24, 24, 27, ${(1 - wave) * 0.38})`;
                        ctx.stroke();
                    }

                    ctx.beginPath();
                    ctx.arc(target_pt.sx, target_pt.sy, dot_r, 0, Math.PI * 2);
                    ctx.fillStyle =
                        route.raw.route_mode === 'direct'
                            ? is_dark
                                ? '#34d399'
                                : '#059669'
                            : is_dark
                              ? '#fafafa'
                              : '#18181b';
                    ctx.globalAlpha = dimmed ? 0.25 : 1;
                    ctx.fill();
                    ctx.globalAlpha = 1;

                    // 为最活跃落点或当前悬停落点绘制防碰撞微标签
                    if ((r_idx < 5 || is_hovered) && !dimmed && target_pt.z > 0.12) {
                        const label_x = target_pt.sx + dot_r + 4;
                        const label_y = target_pt.sy + 3;
                        const has_collision =
                            !is_hovered &&
                            placed_labels.some((prev_lbl) => {
                                return Math.abs(prev_lbl.x - label_x) < 68 && Math.abs(prev_lbl.y - label_y) < 14;
                            });
                        if (!has_collision) {
                            placed_labels.push({ x: label_x, y: label_y });
                            const short_name = route.raw.target_label.split(' · ').pop() || route.raw.target_label;
                            ctx.font = '500 10px "Geist Mono Variable", "PingFang SC", monospace';
                            ctx.fillStyle = is_dark ? 'rgba(250, 250, 250, 0.86)' : 'rgba(24, 24, 27, 0.84)';
                            ctx.fillText(short_name, label_x, label_y);
                        }
                    }
                }
            }

            // 6. 绘制跳板中继菱形节点（◆ 如香港跳板）
            for (const hub of scene.relay_hubs) {
                const hub_pt = project(hub.vec.x, hub.vec.y, hub.vec.z);
                if (hub_pt.z >= -0.04) {
                    const size = 4.2;
                    ctx.save();
                    ctx.translate(hub_pt.sx, hub_pt.sy);
                    ctx.rotate(Math.PI / 4);
                    ctx.fillStyle = is_dark ? '#fbbf24' : '#d97706';
                    ctx.fillRect(-size / 2, -size / 2, size, size);
                    ctx.strokeStyle = is_dark ? '#09090b' : '#ffffff';
                    ctx.lineWidth = 1.2;
                    ctx.strokeRect(-size / 2, -size / 2, size, size);
                    ctx.restore();
                }
            }

            // 7. 绘制内网网关核心原点（双同心环 + 雷达波）
            const home_pt = project(scene.home_vec.x, scene.home_vec.y, scene.home_vec.z);
            if (home_pt.z >= -0.05) {
                const pulse = (time_sec * 0.7) % 1;
                ctx.beginPath();
                ctx.arc(home_pt.sx, home_pt.sy, 4 + pulse * 12, 0, Math.PI * 2);
                ctx.strokeStyle = is_dark
                    ? `rgba(16, 185, 129, ${(1 - pulse) * 0.55})`
                    : `rgba(5, 150, 105, ${(1 - pulse) * 0.5})`;
                ctx.lineWidth = 1.2;
                ctx.stroke();

                ctx.beginPath();
                ctx.arc(home_pt.sx, home_pt.sy, 4.2, 0, Math.PI * 2);
                ctx.fillStyle = is_dark ? '#10b981' : '#059669';
                ctx.fill();
                ctx.lineWidth = 1.5;
                ctx.strokeStyle = is_dark ? '#09090b' : '#ffffff';
                ctx.stroke();
            }

            beacons_ref.current = next_beacons;
            raf_id = window.requestAnimationFrame(render_frame);
        };

        raf_id = window.requestAnimationFrame(render_frame);
        return () => {
            window.cancelAnimationFrame(raf_id);
        };
    }, [page_visible]);

    const find_nearest_beacon = (local_x: number, local_y: number): LiveGlobeRouteItem | null => {
        let best: ScreenBeacon | null = null;
        let best_dist_sq = 18 * 18;
        for (const beacon of beacons_ref.current) {
            const dx = beacon.sx - local_x;
            const dy = beacon.sy - local_y;
            const dist_sq = dx * dx + dy * dy;
            if (dist_sq <= best_dist_sq) {
                best_dist_sq = dist_sq;
                best = beacon;
            }
        }
        return best ? best.route : null;
    };

    const handle_pointer_down = (event: PointerEvent<HTMLCanvasElement>) => {
        dragging_ref.current = true;
        drag_moved_ref.current = false;
        resetting_camera_ref.current = false;
        vel_yaw_ref.current = 0;
        vel_pitch_ref.current = 0;
        last_ptr_ref.current = { x: event.clientX, y: event.clientY };
        event.currentTarget.setPointerCapture(event.pointerId);
    };

    const handle_pointer_move = (event: PointerEvent<HTMLCanvasElement>) => {
        if (dragging_ref.current) {
            const dx = event.clientX - last_ptr_ref.current.x;
            const dy = event.clientY - last_ptr_ref.current.y;
            if (Math.abs(dx) > 2 || Math.abs(dy) > 2) {
                drag_moved_ref.current = true;
            }
            last_ptr_ref.current = { x: event.clientX, y: event.clientY };
            const d_yaw = dx * 0.0055;
            const d_pitch = dy * 0.0055;
            yaw_ref.current += d_yaw;
            pitch_ref.current = Math.max(-1.1, Math.min(1.1, pitch_ref.current + d_pitch));
            vel_yaw_ref.current = d_yaw * 0.45;
            vel_pitch_ref.current = d_pitch * 0.45;
            return;
        }

        const rect = event.currentTarget.getBoundingClientRect();
        const hit = find_nearest_beacon(event.clientX - rect.left, event.clientY - rect.top);
        const next_key = hit ? hit.route_key : null;
        if (hovered_key_ref.current !== next_key) {
            hovered_key_ref.current = next_key;
            set_hovered_route(hit);
        }
    };

    const handle_pointer_up = (event: PointerEvent<HTMLCanvasElement>) => {
        if (!dragging_ref.current) {
            return;
        }
        dragging_ref.current = false;
        if (event.currentTarget.hasPointerCapture(event.pointerId)) {
            event.currentTarget.releasePointerCapture(event.pointerId);
        }
        if (!drag_moved_ref.current) {
            const rect = event.currentTarget.getBoundingClientRect();
            const hit = find_nearest_beacon(event.clientX - rect.left, event.clientY - rect.top);
            if (hit) {
                on_open_live_filtered(hit.filter_keyword);
            }
        }
    };

    const handle_toggle_rotate = () => {
        vel_yaw_ref.current = 0;
        vel_pitch_ref.current = 0;
        set_auto_rotate((prev) => {
            return !prev;
        });
    };

    const handle_reset_camera = () => {
        vel_yaw_ref.current = 0;
        vel_pitch_ref.current = 0;
        resetting_camera_ref.current = true;
        set_resetting_feedback(true);
        if (reset_feedback_timer_ref.current !== null) {
            window.clearTimeout(reset_feedback_timer_ref.current);
        }
        reset_feedback_timer_ref.current = window.setTimeout(() => {
            reset_feedback_timer_ref.current = null;
            set_resetting_feedback(false);
        }, 320);
    };

    const route_count = prepared.routes.length;
    const relay_count = prepared.relay_hubs.length;

    return (
        <section
            aria-label="全球实时连接态势 3D 地球"
            className="flex min-h-[340px] flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card lg:min-h-0"
        >
            <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-2.5">
                <div>
                    <div className="flex items-center gap-2">
                        <h2 className="text-sm font-semibold tracking-tight">全球实时连接态势</h2>
                        <span className="inline-flex items-center gap-1 rounded-full bg-emerald-500/10 px-2 py-0.5 font-mono text-[10px] font-medium text-emerald-600 tabular-nums dark:text-emerald-400">
                            <span className="size-1.5 rounded-full bg-emerald-500" />
                            LIVE
                        </span>
                    </div>
                    <p className="text-xs text-muted-foreground">拖拽旋转球体，点击落点联动过滤对应活跃连接</p>
                </div>

                <div className="flex items-center gap-1">
                    <HoverTooltip content={auto_rotate ? '暂停自转' : '开启自转'}>
                        <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-pressed={!auto_rotate}
                            aria-label={auto_rotate ? '暂停地球自转' : '开启地球自转'}
                            onClick={handle_toggle_rotate}
                            className={cn(
                                'size-7 active:scale-95',
                                auto_rotate
                                    ? 'text-muted-foreground hover:text-foreground'
                                    : 'bg-muted text-foreground',
                            )}
                        >
                            {auto_rotate ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
                        </Button>
                    </HoverTooltip>

                    <HoverTooltip content="重置太平洋跨洋视角">
                        <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label="重置 3D 视角"
                            onClick={handle_reset_camera}
                            className={cn(
                                'size-7 text-muted-foreground hover:text-foreground active:scale-95',
                                resetting_feedback && 'bg-muted text-foreground',
                            )}
                        >
                            <Compass
                                className={cn(
                                    'size-3.5 transition-transform duration-300',
                                    resetting_feedback && '-rotate-45',
                                )}
                            />
                        </Button>
                    </HoverTooltip>

                    <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        onClick={() => {
                            on_open_live_filtered();
                        }}
                        className="text-muted-foreground hover:text-foreground"
                    >
                        实时连接
                        <ArrowRight className="size-3.5" />
                    </Button>
                </div>
            </div>

            <div ref={stage_ref} className="relative min-h-0 flex-1 overflow-hidden">
                <canvas
                    ref={canvas_ref}
                    onPointerDown={handle_pointer_down}
                    onPointerMove={handle_pointer_move}
                    onPointerUp={handle_pointer_up}
                    onPointerLeave={() => {
                        dragging_ref.current = false;
                        if (hovered_key_ref.current !== null) {
                            hovered_key_ref.current = null;
                            set_hovered_route(null);
                        }
                    }}
                    className={cn(
                        'block h-full w-full touch-none',
                        hovered_route ? 'cursor-pointer' : 'cursor-grab active:cursor-grabbing',
                    )}
                />

                <div className="pointer-events-none absolute top-2.5 left-3.5 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
                    <span className="inline-flex items-center gap-1.5">
                        <span className="size-2 rounded-full bg-emerald-500" />
                        网关 / 直连
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                        <span className="size-2 rotate-45 bg-amber-500" />
                        跳板中继
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                        <span className="size-2 rounded-full bg-foreground" />
                        外传脉冲
                    </span>
                    <span className="inline-flex items-center gap-1.5">
                        <span className="size-2 rounded-full bg-sky-500" />
                        下行回流
                    </span>
                </div>

                <div className="pointer-events-none absolute bottom-2.5 left-3.5 flex items-center gap-2 rounded-md border border-border/70 bg-background/85 px-2.5 py-1 font-mono text-[11px] text-muted-foreground tabular-nums backdrop-blur-xs">
                    <span>
                        落点 <strong className="text-foreground">{route_count}</strong>
                    </span>
                    {relay_count > 0 && (
                        <>
                            <span>·</span>
                            <span>
                                跳板 <strong className="text-foreground">{relay_count}</strong>
                            </span>
                        </>
                    )}
                    <span>·</span>
                    <span className="text-foreground">↑ {FormatTools.format_speed(globe_data?.upload_speed_bps || 0)}</span>
                    <span>↓ {FormatTools.format_speed(globe_data?.download_speed_bps || 0)}</span>
                </div>

                {hovered_route && (
                    <div className="pointer-events-none absolute right-3 bottom-2.5 z-20 w-[236px] rounded-lg border border-border bg-popover/95 p-2.5 text-xs text-popover-foreground shadow-lg backdrop-blur-xs">
                        <div className="flex items-center justify-between gap-2">
                            <div className="flex min-w-0 items-center gap-1.5 font-medium">
                                <CountryFlag code={hovered_route.target_code} />
                                <span className="truncate">{hovered_route.target_label}</span>
                            </div>
                            <Badge
                                variant={hovered_route.route_mode === 'direct' ? 'emerald' : 'outline'}
                                className="h-4 shrink-0 px-1.5 py-0 text-[10px]"
                            >
                                {hovered_route.route_mode === 'direct'
                                    ? '直连'
                                    : hovered_route.route_mode === 'chain'
                                      ? '链式跳板'
                                      : '代理'}
                            </Badge>
                        </div>

                        <div className="mt-1.5 space-y-1 border-t border-border/70 pt-1.5 text-[11px] text-muted-foreground">
                            <div className="truncate">
                                线路：<span className="text-foreground">{hovered_route.node_label}</span>
                            </div>
                            <div className="truncate font-mono">
                                代表：<span className="text-foreground">{hovered_route.top_host}</span> ({hovered_route.conn_count}条)
                            </div>
                            <div className="flex items-center justify-between font-mono tabular-nums">
                                <span className="text-foreground">↑ {FormatTools.format_speed(hovered_route.upload_speed_bps)}</span>
                                <span className="text-sky-600 dark:text-sky-400">
                                    ↓ {FormatTools.format_speed(hovered_route.download_speed_bps)}
                                </span>
                            </div>
                            <div className="pt-0.5 text-[10px] font-medium text-foreground">点击筛选该地区活跃连接 →</div>
                        </div>
                    </div>
                )}
            </div>
        </section>
    );
});

function sample_arc_at(samples: Float32Array, progress: number): Vec3 {
    const clamped = Math.max(0, Math.min(1, progress));
    const scaled = clamped * ARC_STEPS;
    const idx0 = Math.min(ARC_STEPS - 1, Math.floor(scaled));
    const frac = scaled - idx0;
    const o0 = idx0 * 3;
    const o1 = (idx0 + 1) * 3;
    return {
        x: samples[o0] + (samples[o1] - samples[o0]) * frac,
        y: samples[o0 + 1] + (samples[o1 + 1] - samples[o0 + 1]) * frac,
        z: samples[o0 + 2] + (samples[o1 + 2] - samples[o0 + 2]) * frac,
    };
}

function draw_arc_comet(
    ctx: CanvasRenderingContext2D,
    samples: Float32Array,
    head_pos: number,
    dir: 1 | -1,
    project: (vx: number, vy: number, vz: number) => { sx: number; sy: number; z: number },
    rgb: string,
    head_radius: number,
) {
    const head_vec = sample_arc_at(samples, head_pos);
    const head_pt = project(head_vec.x, head_vec.y, head_vec.z);
    if (head_pt.z < -0.18) {
        return;
    }

    for (let tail = 3; tail >= 1; tail -= 1) {
        const tail_pos = head_pos - dir * tail * 0.026;
        if (tail_pos < 0 || tail_pos > 1) {
            continue;
        }
        const tail_vec = sample_arc_at(samples, tail_pos);
        const tail_pt = project(tail_vec.x, tail_vec.y, tail_vec.z);
        if (tail_pt.z < -0.18) {
            continue;
        }
        const ratio = (4 - tail) / 4;
        ctx.beginPath();
        ctx.arc(tail_pt.sx, tail_pt.sy, head_radius * (0.45 + ratio * 0.35), 0, Math.PI * 2);
        ctx.fillStyle = `rgba(${rgb}, ${(ratio * 0.42).toFixed(2)})`;
        ctx.fill();
    }

    ctx.beginPath();
    ctx.arc(head_pt.sx, head_pt.sy, head_radius, 0, Math.PI * 2);
    ctx.fillStyle = `rgba(${rgb}, 0.96)`;
    ctx.fill();
}
