import { memo, useEffect, useId, useMemo, useRef, useState, type MouseEvent } from 'react';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { HourlyBarPoint, TrendPoint } from '@/lib/types';

const { cn } = StyleUtils;

/**
 * 监听容器宽度变化，以 1:1 真实像素渲染 SVG，避免 viewBox 缩放导致的线条与文字失真。
 * @param default_width 初始默认宽度。
 * @returns 容器引用与实时宽度。
 */
function useContainerWidth(default_width = 520) {
    const container_ref = useRef<HTMLDivElement>(null);
    const [container_width, set_container_width] = useState(default_width);

    useEffect(() => {
        const element = container_ref.current;
        if (!element) {
            return;
        }
        const update_width = () => {
            const measured = Math.floor(element.getBoundingClientRect().width);
            if (measured > 0) {
                set_container_width(measured);
            }
        };
        update_width();

        if (typeof ResizeObserver === 'undefined') {
            window.addEventListener('resize', update_width);
            return () => {
                window.removeEventListener('resize', update_width);
            };
        }

        const observer = new ResizeObserver((entries) => {
            const cr_width = Math.floor(entries[0]?.contentRect.width || 0);
            if (cr_width > 0) {
                set_container_width((prev) => {
                    return prev === cr_width ? prev : cr_width;
                });
            } else {
                update_width();
            }
        });
        observer.observe(element);
        return () => {
            observer.disconnect();
        };
    }, []);

    return { container_ref, container_width };
}

interface TrafficTrendChartProps {
    points: TrendPoint[];
    height?: number;
    className?: string;
}

/**
 * 极简响应式双折线/面积流量趋势图，支持鼠标悬停垂线与浮动精确数值卡片。
 * @param props 趋势序列点、高度与容器样式。
 * @returns SVG 趋势图组件。
 */
export const TrafficTrendChart = memo(function TrafficTrendChart({
    points,
    height = 188,
    className,
}: TrafficTrendChartProps) {
    const gradient_id = useId();
    const { container_ref, container_width } = useContainerWidth(640);
    const [hover_index, set_hover_index] = useState<number | null>(null);

    const pad_left = 56;
    const pad_right = 14;
    const pad_top = 12;
    const pad_bottom = 24;
    const plot_width = Math.max(80, container_width - pad_left - pad_right);
    const plot_height = Math.max(60, height - pad_top - pad_bottom);

    const max_bytes = useMemo(() => {
        let peak = 0;
        for (const point of points) {
            if (point.upload_bytes > peak) {
                peak = point.upload_bytes;
            }
            if (point.download_bytes > peak) {
                peak = point.download_bytes;
            }
        }
        return peak > 0 ? peak : 1024;
    }, [points]);

    const coords = useMemo(() => {
        const count = points.length;
        if (count === 0) {
            return [];
        }
        return points.map((point, index) => {
            const ratio_x = count === 1 ? 0.5 : index / (count - 1);
            const pos_x = pad_left + ratio_x * plot_width;
            const up_y = pad_top + plot_height - (Math.min(point.upload_bytes, max_bytes) / max_bytes) * plot_height;
            const down_y = pad_top + plot_height - (Math.min(point.download_bytes, max_bytes) / max_bytes) * plot_height;
            return {
                point,
                pos_x,
                up_y,
                down_y,
            };
        });
    }, [max_bytes, pad_left, pad_top, plot_height, plot_width, points]);

    const paths = useMemo(() => {
        if (coords.length === 0) {
            return { up_line: '', up_area: '', down_line: '', down_area: '' };
        }
        const baseline_y = pad_top + plot_height;
        const first_coord = coords[0];
        const last_coord = coords[coords.length - 1];

        const up_segments = coords.map((coord, index) => {
            return `${index === 0 ? 'M' : 'L'} ${coord.pos_x.toFixed(1)} ${coord.up_y.toFixed(1)}`;
        });
        const down_segments = coords.map((coord, index) => {
            return `${index === 0 ? 'M' : 'L'} ${coord.pos_x.toFixed(1)} ${coord.down_y.toFixed(1)}`;
        });

        const up_line = up_segments.join(' ');
        const down_line = down_segments.join(' ');
        const up_area = `${up_line} L ${last_coord.pos_x.toFixed(1)} ${baseline_y.toFixed(1)} L ${first_coord.pos_x.toFixed(1)} ${baseline_y.toFixed(1)} Z`;
        const down_area = `${down_line} L ${last_coord.pos_x.toFixed(1)} ${baseline_y.toFixed(1)} L ${first_coord.pos_x.toFixed(1)} ${baseline_y.toFixed(1)} Z`;

        return { up_line, up_area, down_line, down_area };
    }, [coords, pad_top, plot_height]);

    const x_tick_indices = useMemo(() => {
        const total = coords.length;
        if (total <= 6) {
            return coords.map((_, index) => {
                return index;
            });
        }
        const max_ticks = container_width < 440 ? 4 : 6;
        const step = Math.max(1, Math.ceil((total - 1) / max_ticks));
        const indices: number[] = [];
        for (let index = 0; index < total; index += step) {
            indices.push(index);
        }
        if (indices[indices.length - 1] !== total - 1) {
            if (total - 1 - indices[indices.length - 1] < Math.floor(step / 2)) {
                indices[indices.length - 1] = total - 1;
            } else {
                indices.push(total - 1);
            }
        }
        return indices;
    }, [container_width, coords]);

    /**
     * 根据鼠标位置吸附最近时间点索引。
     * @param event SVG 鼠标移动事件。
     */
    const handle_mouse_move = (event: MouseEvent<SVGSVGElement>) => {
        if (coords.length === 0) {
            return;
        }
        if (coords.length === 1) {
            set_hover_index(0);
            return;
        }
        const rel_x = event.nativeEvent.offsetX;
        const clamped_ratio = Math.min(1, Math.max(0, (rel_x - pad_left) / plot_width));
        const next_index = Math.round(clamped_ratio * (coords.length - 1));
        set_hover_index((prev) => {
            return prev === next_index ? prev : next_index;
        });
    };

    if (points.length === 0) {
        return (
            <div className={cn('flex items-center justify-center rounded-md border border-dashed border-border text-xs text-muted-foreground', className)} style={{ height }}>
                暂无时间序列数据
            </div>
        );
    }

    const active_coord = hover_index !== null && coords[hover_index] ? coords[hover_index] : null;
    const tooltip_on_left = active_coord ? active_coord.pos_x > container_width * 0.6 : false;

    return (
        <div ref={container_ref} className={cn('relative w-full select-none', className)}>
            <svg
                width={container_width}
                height={height}
                onMouseMove={handle_mouse_move}
                onMouseLeave={() => {
                    set_hover_index(null);
                }}
                className="block overflow-visible"
            >
                <defs>
                    <linearGradient id={`${gradient_id}-up`} x1="0" y1="0" x2="0" y2="1">
                        <stop offset="0%" stopColor="currentColor" stopOpacity="0.14" />
                        <stop offset="100%" stopColor="currentColor" stopOpacity="0.0" />
                    </linearGradient>
                </defs>

                {[0, 0.5, 1].map((tick_ratio) => {
                    const line_y = pad_top + plot_height - tick_ratio * plot_height;
                    const label_value = tick_ratio === 0 ? '0 B' : FormatTools.format_bytes(max_bytes * tick_ratio);
                    return (
                        <g key={tick_ratio}>
                            <line
                                x1={pad_left}
                                y1={line_y}
                                x2={container_width - pad_right}
                                y2={line_y}
                                className="stroke-border"
                                strokeWidth="1"
                                strokeDasharray={tick_ratio === 0 ? undefined : '3 3'}
                            />
                            <text
                                x={pad_left - 8}
                                y={line_y + 3.5}
                                textAnchor="end"
                                className="fill-muted-foreground font-mono text-[10px] tabular-nums"
                            >
                                {label_value}
                            </text>
                        </g>
                    );
                })}

                {paths.down_area && <path d={paths.down_area} className="fill-muted-foreground/[0.06]" />}
                {paths.down_line && (
                    <path
                        d={paths.down_line}
                        fill="none"
                        className="stroke-muted-foreground/65"
                        strokeWidth="1.5"
                        strokeDasharray="3 2.5"
                        strokeLinejoin="round"
                    />
                )}

                {paths.up_area && <path d={paths.up_area} fill={`url(#${gradient_id}-up)`} className="text-foreground" />}
                {paths.up_line && (
                    <path
                        d={paths.up_line}
                        fill="none"
                        className="stroke-foreground"
                        strokeWidth="1.8"
                        strokeLinejoin="round"
                        strokeLinecap="round"
                    />
                )}

                {coords.length === 1 && (
                    <>
                        <circle cx={coords[0].pos_x} cy={coords[0].down_y} r="3" className="fill-muted-foreground" />
                        <circle cx={coords[0].pos_x} cy={coords[0].up_y} r="3.5" className="fill-foreground" />
                    </>
                )}

                {x_tick_indices.map((tick_idx) => {
                    const coord = coords[tick_idx];
                    if (!coord) {
                        return null;
                    }
                    return (
                        <text
                            key={tick_idx}
                            x={coord.pos_x}
                            y={height - 5}
                            textAnchor="middle"
                            className="fill-muted-foreground font-mono text-[10px] tabular-nums"
                        >
                            {coord.point.label}
                        </text>
                    );
                })}

                {active_coord && (
                    <g className="pointer-events-none">
                        <line
                            x1={active_coord.pos_x}
                            y1={pad_top}
                            x2={active_coord.pos_x}
                            y2={pad_top + plot_height}
                            className="stroke-foreground/35"
                            strokeWidth="1"
                        />
                        <circle
                            cx={active_coord.pos_x}
                            cy={active_coord.down_y}
                            r="3.5"
                            className="fill-background stroke-muted-foreground"
                            strokeWidth="1.75"
                        />
                        <circle
                            cx={active_coord.pos_x}
                            cy={active_coord.up_y}
                            r="4"
                            className="fill-foreground stroke-background"
                            strokeWidth="1.5"
                        />
                    </g>
                )}
            </svg>

            {active_coord && (
                <div
                    style={{
                        top: 8,
                        left: tooltip_on_left ? Math.max(pad_left, active_coord.pos_x - 178) : Math.min(container_width - 178, active_coord.pos_x + 12),
                    }}
                    className="pointer-events-none absolute z-20 w-[166px] rounded-lg border border-border bg-popover/95 px-2.5 py-2 text-[11px] text-popover-foreground shadow-md backdrop-blur-xs"
                >
                    <div className="mb-1 flex items-center justify-between border-b border-border/70 pb-1 font-mono font-medium tabular-nums">
                        <span>{active_coord.point.label}</span>
                        <span className="text-muted-foreground">{FormatTools.format_number(active_coord.point.req_count)} 请求</span>
                    </div>
                    <div className="space-y-0.5 font-mono tabular-nums">
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span className="size-1.5 rounded-full bg-foreground" />
                                上传
                            </span>
                            <span className="font-semibold text-foreground">{FormatTools.format_bytes(active_coord.point.upload_bytes)}</span>
                        </div>
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span className="size-1.5 rounded-full bg-muted-foreground/70" />
                                下载
                            </span>
                            <span>{FormatTools.format_bytes(active_coord.point.download_bytes)}</span>
                        </div>
                    </div>
                </div>
            )}
        </div>
    );
});

interface TrafficBarChartProps {
    points: TrendPoint[];
    granularity: 'hour' | 'day';
    height?: number;
    className?: string;
}

/**
 * 极简响应式上下行双色分段柱状图（下段上传、上段下载；24h 按小时柱状，7d/30d 按每日柱状），支持悬停插槽高亮与精确数值浮层。
 * @param props 时间分桶序列、时间粒度、高度与容器样式。
 * @returns SVG 柱状图组件。
 */
export const TrafficBarChart = memo(function TrafficBarChart({
    points,
    granularity,
    height = 172,
    className,
}: TrafficBarChartProps) {
    const clip_id_prefix = useId();
    const { container_ref, container_width } = useContainerWidth(640);
    const [hover_index, set_hover_index] = useState<number | null>(null);

    const pad_left = 56;
    const pad_right = 12;
    const pad_top = 12;
    const pad_bottom = 24;
    const plot_width = Math.max(100, container_width - pad_left - pad_right);
    const plot_height = Math.max(60, height - pad_top - pad_bottom);

    const max_total_bytes = useMemo(() => {
        let peak = 0;
        for (const point of points) {
            const sum = point.upload_bytes + point.download_bytes;
            if (sum > peak) {
                peak = sum;
            }
        }
        return peak > 0 ? peak : 1024;
    }, [points]);

    const x_tick_set = useMemo(() => {
        const total = points.length;
        const selected = new Set<number>();
        if (total <= 10) {
            for (let idx = 0; idx < total; idx += 1) {
                selected.add(idx);
            }
            return selected;
        }
        const max_labels = container_width >= 760 ? 12 : container_width >= 440 ? 8 : 5;
        const step = Math.max(1, Math.ceil((total - 1) / (max_labels - 1)));
        for (let idx = 0; idx < total; idx += step) {
            selected.add(idx);
        }
        const last_added = Math.max(...Array.from(selected));
        if (last_added !== total - 1) {
            if (total - 1 - last_added < Math.ceil(step * 0.6)) {
                selected.delete(last_added);
            }
            selected.add(total - 1);
        }
        return selected;
    }, [container_width, points.length]);

    if (points.length === 0) {
        return (
            <div
                className={cn(
                    'flex items-center justify-center rounded-md border border-dashed border-border text-xs text-muted-foreground',
                    className,
                )}
                style={{ height }}
            >
                暂无时间序列数据
            </div>
        );
    }

    const count = points.length;
    const slot_width = plot_width / count;
    const max_bar_width = count <= 10 ? 22 : count <= 24 ? 14 : 11;
    const bar_width = Math.max(4, Math.min(max_bar_width, Math.floor(slot_width * 0.62)));

    const active_point = hover_index !== null && points[hover_index] ? points[hover_index] : null;
    const active_center_x = hover_index !== null ? pad_left + hover_index * slot_width + slot_width / 2 : 0;
    const tooltip_on_left = active_center_x > container_width * 0.56;

    const format_bucket_title = (label: string) => {
        if (granularity === 'hour' && label.endsWith(':00')) {
            const hour_prefix = label.slice(0, 2);
            return `${hour_prefix}:00–${hour_prefix}:59`;
        }
        return granularity === 'day' ? `${label}（单日）` : label;
    };

    return (
        <div ref={container_ref} className={cn('relative w-full select-none', className)}>
            <svg
                width={container_width}
                height={height}
                onMouseLeave={() => {
                    set_hover_index(null);
                }}
                className="block overflow-visible"
            >
                {[0, 0.5, 1].map((tick_ratio) => {
                    const line_y = pad_top + plot_height - tick_ratio * plot_height;
                    const label_value = tick_ratio === 0 ? '0 B' : FormatTools.format_bytes(max_total_bytes * tick_ratio);
                    return (
                        <g key={tick_ratio}>
                            <line
                                x1={pad_left}
                                y1={line_y}
                                x2={container_width - pad_right}
                                y2={line_y}
                                className="stroke-border"
                                strokeWidth="1"
                                strokeDasharray={tick_ratio === 0 ? undefined : '3 3'}
                            />
                            <text
                                x={pad_left - 8}
                                y={line_y + 3.5}
                                textAnchor="end"
                                className="fill-muted-foreground font-mono text-[10px] tabular-nums"
                            >
                                {label_value}
                            </text>
                        </g>
                    );
                })}

                {points.map((point, index) => {
                    const slot_x = pad_left + index * slot_width;
                    const bar_x = slot_x + (slot_width - bar_width) / 2;
                    const total_bytes = point.upload_bytes + point.download_bytes;
                    const has_up = point.upload_bytes > 0;
                    const has_down = point.download_bytes > 0;
                    const is_hovered = hover_index === index;

                    const total_height =
                        total_bytes > 0
                            ? Math.max(4, (Math.min(total_bytes, max_total_bytes) / max_total_bytes) * plot_height)
                            : 2;
                    const total_y = pad_top + plot_height - total_height;

                    const min_seg = total_height >= 6 ? 2.5 : total_height / 2;
                    const up_height =
                        has_up && has_down
                            ? Math.min(total_height - min_seg, Math.max(min_seg, (point.upload_bytes / total_bytes) * total_height))
                            : has_up
                              ? total_height
                              : 0;
                    const down_height = has_up && has_down ? total_height - up_height : has_down ? total_height : 0;
                    const clip_id = `${clip_id_prefix}-tb-${index}`;

                    return (
                        <g
                            key={`${point.ts}-${index}`}
                            onMouseEnter={() => {
                                set_hover_index(index);
                            }}
                        >
                            <rect
                                x={slot_x}
                                y={pad_top}
                                width={slot_width}
                                height={plot_height}
                                rx="3"
                                className={cn('fill-transparent transition-colors', is_hovered && 'fill-accent/65')}
                            />

                            {total_bytes === 0 ? (
                                <rect
                                    x={bar_x}
                                    y={total_y}
                                    width={bar_width}
                                    height={2}
                                    rx="1"
                                    className="fill-muted-foreground/20"
                                />
                            ) : has_up && has_down ? (
                                <>
                                    <clipPath id={clip_id}>
                                        <rect x={bar_x} y={total_y} width={bar_width} height={total_height} rx="2.5" />
                                    </clipPath>
                                    <g clipPath={`url(#${clip_id})`} className={cn('transition-opacity', is_hovered && 'opacity-90')}>
                                        <rect
                                            x={bar_x}
                                            y={total_y}
                                            width={bar_width}
                                            height={Math.max(0, down_height - (total_height >= 7 ? 0.8 : 0))}
                                            className="fill-zinc-300 dark:fill-zinc-600"
                                        />
                                        <rect
                                            x={bar_x}
                                            y={total_y + down_height}
                                            width={bar_width}
                                            height={up_height}
                                            className="fill-foreground"
                                        />
                                    </g>
                                </>
                            ) : (
                                <rect
                                    x={bar_x}
                                    y={total_y}
                                    width={bar_width}
                                    height={total_height}
                                    rx="2.5"
                                    className={cn(
                                        'transition-opacity',
                                        has_up ? 'fill-foreground' : 'fill-zinc-300 dark:fill-zinc-600',
                                        is_hovered && 'opacity-90',
                                    )}
                                />
                            )}

                            {x_tick_set.has(index) && (
                                <text
                                    x={slot_x + slot_width / 2}
                                    y={height - 5}
                                    textAnchor="middle"
                                    className={cn(
                                        'font-mono text-[10px] tabular-nums',
                                        is_hovered ? 'fill-foreground font-medium' : 'fill-muted-foreground',
                                    )}
                                >
                                    {point.label}
                                </text>
                            )}
                        </g>
                    );
                })}
            </svg>

            {active_point && (
                <div
                    style={{
                        top: 6,
                        left: tooltip_on_left
                            ? Math.max(pad_left, active_center_x - 188)
                            : Math.min(container_width - 188, active_center_x + 12),
                    }}
                    className="pointer-events-none absolute z-20 w-[176px] rounded-lg border border-border bg-popover/95 px-2.5 py-2 text-[11px] text-popover-foreground shadow-md backdrop-blur-xs"
                >
                    <div className="mb-1 flex items-center justify-between border-b border-border/70 pb-1 font-mono font-medium tabular-nums">
                        <span>{format_bucket_title(active_point.label)}</span>
                        <span className="text-muted-foreground">{FormatTools.format_number(active_point.req_count)} 请求</span>
                    </div>
                    <div className="space-y-0.5 font-mono tabular-nums">
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span className="size-2 rounded-[2px] bg-foreground" />
                                上传
                            </span>
                            <span className="font-semibold text-foreground">{FormatTools.format_bytes(active_point.upload_bytes)}</span>
                        </div>
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span className="size-2 rounded-[2px] bg-zinc-300 dark:bg-zinc-600" />
                                下载
                            </span>
                            <span>{FormatTools.format_bytes(active_point.download_bytes)}</span>
                        </div>
                        <div className="flex items-center justify-between border-t border-border/50 pt-0.5">
                            <span className="text-muted-foreground">合计</span>
                            <span>{FormatTools.format_bytes(active_point.upload_bytes + active_point.download_bytes)}</span>
                        </div>
                    </div>
                </div>
            )}
        </div>
    );
});

interface HourlyBarChartProps {
    points: HourlyBarPoint[];
    height?: number;
    className?: string;
}

/**
 * 24 小时上下行双色分段柱状图（下段上传、上段下载），对凌晨 01:00–05:59 上传段做醒目的琥珀语义色高亮。
 * @param props 24 小时分布数据、高度与样式。
 * @returns SVG 柱状图组件。
 */
export const HourlyBarChart = memo(function HourlyBarChart({ points, height = 156, className }: HourlyBarChartProps) {
    const clip_id_prefix = useId();
    const { container_ref, container_width } = useContainerWidth(460);
    const [hover_hour, set_hover_hour] = useState<number | null>(null);

    const normalized_hours = useMemo(() => {
        const by_hour = new Map<number, HourlyBarPoint>();
        for (const item of points) {
            by_hour.set(item.hour, item);
        }
        return Array.from({ length: 24 }, (_, hour_num) => {
            const existing = by_hour.get(hour_num);
            const is_night_slot = existing ? existing.is_night : hour_num >= 1 && hour_num < 6;
            return {
                hour: hour_num,
                is_night: is_night_slot,
                upload_bytes: existing?.upload_bytes || 0,
                download_bytes: existing?.download_bytes || 0,
                req_count: existing?.req_count || 0,
            };
        });
    }, [points]);

    const max_total_bytes = useMemo(() => {
        let peak = 0;
        for (const slot of normalized_hours) {
            const total = slot.upload_bytes + slot.download_bytes;
            if (total > peak) {
                peak = total;
            }
        }
        return peak > 0 ? peak : 1024;
    }, [normalized_hours]);

    const pad_left = 52;
    const pad_right = 8;
    const pad_top = 18;
    const pad_bottom = 22;
    const plot_width = Math.max(120, container_width - pad_left - pad_right);
    const plot_height = Math.max(60, height - pad_top - pad_bottom);
    const slot_width = plot_width / 24;
    const bar_width = Math.max(4, Math.floor(slot_width * 0.64));

    const active_slot = hover_hour !== null ? normalized_hours[hover_hour] || null : null;
    const active_pos_x = hover_hour !== null ? pad_left + hover_hour * slot_width + slot_width / 2 : 0;
    const tooltip_on_left = active_pos_x > container_width * 0.56;

    return (
        <div ref={container_ref} className={cn('relative w-full select-none', className)}>
            <svg
                width={container_width}
                height={height}
                onMouseLeave={() => {
                    set_hover_hour(null);
                }}
                className="block overflow-visible"
            >
                <rect
                    x={pad_left + 1 * slot_width}
                    y={pad_top - 4}
                    width={5 * slot_width}
                    height={plot_height + 4}
                    rx="3"
                    className="fill-amber-500/[0.08] dark:fill-amber-400/[0.09]"
                />
                <text
                    x={pad_left + 3.5 * slot_width}
                    y={11}
                    textAnchor="middle"
                    className="fill-amber-700 font-mono text-[10px] font-medium dark:fill-amber-400"
                >
                    01:00–06:00 凌晨
                </text>

                {[0, 0.5, 1].map((tick_ratio) => {
                    const line_y = pad_top + plot_height - tick_ratio * plot_height;
                    const label_text = tick_ratio === 0 ? '0 B' : FormatTools.format_bytes(max_total_bytes * tick_ratio);
                    return (
                        <g key={tick_ratio}>
                            <line
                                x1={pad_left}
                                y1={line_y}
                                x2={container_width - pad_right}
                                y2={line_y}
                                className="stroke-border"
                                strokeWidth="1"
                                strokeDasharray={tick_ratio === 0 ? undefined : '3 3'}
                            />
                            <text
                                x={pad_left - 6}
                                y={line_y + 3.5}
                                textAnchor="end"
                                className="fill-muted-foreground font-mono text-[10px] tabular-nums"
                            >
                                {label_text}
                            </text>
                        </g>
                    );
                })}

                {normalized_hours.map((slot) => {
                    const slot_x = pad_left + slot.hour * slot_width;
                    const bar_x = slot_x + (slot_width - bar_width) / 2;
                    const total_bytes = slot.upload_bytes + slot.download_bytes;
                    const has_up = slot.upload_bytes > 0;
                    const has_down = slot.download_bytes > 0;
                    const is_hovered = hover_hour === slot.hour;

                    const total_height =
                        total_bytes > 0
                            ? Math.max(4, (Math.min(total_bytes, max_total_bytes) / max_total_bytes) * plot_height)
                            : 2;
                    const total_y = pad_top + plot_height - total_height;

                    const min_seg = total_height >= 6 ? 2.5 : total_height / 2;
                    const up_height =
                        has_up && has_down
                            ? Math.min(total_height - min_seg, Math.max(min_seg, (slot.upload_bytes / total_bytes) * total_height))
                            : has_up
                              ? total_height
                              : 0;
                    const down_height = has_up && has_down ? total_height - up_height : has_down ? total_height : 0;

                    const up_fill_class = slot.is_night
                        ? 'fill-amber-500 dark:fill-amber-400'
                        : 'fill-foreground/90';
                    const down_fill_class = 'fill-zinc-300 dark:fill-zinc-600';
                    const clip_id = `${clip_id_prefix}-hb-${slot.hour}`;

                    return (
                        <g
                            key={slot.hour}
                            onMouseEnter={() => {
                                set_hover_hour(slot.hour);
                            }}
                        >
                            <rect
                                x={slot_x}
                                y={pad_top}
                                width={slot_width}
                                height={plot_height}
                                className={cn('fill-transparent transition-colors', is_hovered && 'fill-accent/60')}
                            />

                            {total_bytes === 0 ? (
                                <rect
                                    x={bar_x}
                                    y={total_y}
                                    width={bar_width}
                                    height={2}
                                    rx="1"
                                    className="fill-muted-foreground/20"
                                />
                            ) : has_up && has_down ? (
                                <>
                                    <clipPath id={clip_id}>
                                        <rect x={bar_x} y={total_y} width={bar_width} height={total_height} rx="2.5" />
                                    </clipPath>
                                    <g clipPath={`url(#${clip_id})`} className={cn('transition-opacity', is_hovered && 'opacity-90')}>
                                        <rect
                                            x={bar_x}
                                            y={total_y}
                                            width={bar_width}
                                            height={Math.max(0, down_height - (total_height >= 7 ? 0.8 : 0))}
                                            className={down_fill_class}
                                        />
                                        <rect
                                            x={bar_x}
                                            y={total_y + down_height}
                                            width={bar_width}
                                            height={up_height}
                                            className={up_fill_class}
                                        />
                                    </g>
                                </>
                            ) : (
                                <rect
                                    x={bar_x}
                                    y={total_y}
                                    width={bar_width}
                                    height={total_height}
                                    rx="2.5"
                                    className={cn(
                                        'transition-opacity',
                                        has_up ? up_fill_class : down_fill_class,
                                        is_hovered && 'opacity-90',
                                    )}
                                />
                            )}

                            {slot.hour % 3 === 0 && (
                                <text
                                    x={slot_x + slot_width / 2}
                                    y={height - 4}
                                    textAnchor="middle"
                                    className={cn(
                                        'font-mono text-[10px] tabular-nums',
                                        slot.hour === 3 ? 'fill-amber-700 font-medium dark:fill-amber-400' : 'fill-muted-foreground',
                                    )}
                                >
                                    {String(slot.hour).padStart(2, '0')}
                                </text>
                            )}
                        </g>
                    );
                })}
            </svg>

            {active_slot && (
                <div
                    style={{
                        top: 6,
                        left: tooltip_on_left ? Math.max(pad_left, active_pos_x - 182) : Math.min(container_width - 182, active_pos_x + 10),
                    }}
                    className="pointer-events-none absolute z-20 w-[172px] rounded-lg border border-border bg-popover/95 px-2.5 py-2 text-[11px] text-popover-foreground shadow-md backdrop-blur-xs"
                >
                    <div className="mb-1 flex items-center justify-between border-b border-border/70 pb-1 font-mono font-medium tabular-nums">
                        <span>
                            {String(active_slot.hour).padStart(2, '0')}:00–{String(active_slot.hour).padStart(2, '0')}:59
                        </span>
                        {active_slot.is_night && <span className="text-amber-600 dark:text-amber-400">凌晨</span>}
                    </div>
                    <div className="space-y-0.5 font-mono tabular-nums">
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span
                                    className={cn(
                                        'size-2 rounded-[2px]',
                                        active_slot.is_night ? 'bg-amber-500 dark:bg-amber-400' : 'bg-foreground',
                                    )}
                                />
                                上传
                            </span>
                            <span className={cn('font-semibold', active_slot.is_night && active_slot.upload_bytes > 0 && 'text-amber-600 dark:text-amber-400')}>
                                {FormatTools.format_bytes(active_slot.upload_bytes)}
                            </span>
                        </div>
                        <div className="flex items-center justify-between">
                            <span className="inline-flex items-center gap-1.5 text-muted-foreground">
                                <span className="size-2 rounded-[2px] bg-zinc-300 dark:bg-zinc-600" />
                                下载
                            </span>
                            <span>{FormatTools.format_bytes(active_slot.download_bytes)}</span>
                        </div>
                        <div className="flex items-center justify-between border-t border-border/50 pt-0.5">
                            <span className="text-muted-foreground">请求数</span>
                            <span>{FormatTools.format_number(active_slot.req_count)}</span>
                        </div>
                    </div>
                </div>
            )}
        </div>
    );
});
