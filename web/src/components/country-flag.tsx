import { memo, useState } from 'react';
import { Globe, Network } from 'lucide-react';
import { HoverTooltip } from '@/components/ui/tooltip';
import StyleUtils from '@/lib/utils';
import type { GeoInfo } from '@/lib/types';

const { cn } = StyleUtils;

/**
 * 组合目标 IP 与完整归属地详情字符串，供 shadcn Tooltip 悬停呈现。
 * @param geo 后端解析的归属地结构。
 * @param ip 目标 IP 或带端口地址。
 * @returns 可读的完整提示文案。
 */
export function format_geo_tooltip(geo?: GeoInfo | null, ip?: string): string {
    const clean_ip = (ip || '').trim();
    const detail = (geo?.detail || geo?.label || '').trim();
    if (clean_ip && detail) {
        return `${clean_ip} — ${detail}`;
    }
    return detail || clean_ip;
}

interface CountryFlagProps {
    code?: string | null;
    title?: string;
    className?: string;
}

/**
 * 离线矢量国旗/地区旗帜图标（16×11px 3:2 比例），固定宽高避免布局偏移且无需外部网络请求。
 * @param props 两位 ISO 国家/地区代码（或 `LAN`）与样式类名。
 * @returns 国旗图标节点。
 */
export const CountryFlag = memo(function CountryFlag({ code, title, className }: CountryFlagProps) {
    const upper_code = (code || '').trim().toUpperCase();
    const [failed_code, set_failed_code] = useState<string | null>(null);
    const img_failed = failed_code === upper_code;

    if (upper_code === 'LAN') {
        return (
            <span
                aria-label={title || '内网地址'}
                className={cn(
                    'inline-flex h-[11px] w-4 shrink-0 items-center justify-center rounded-[2px] bg-muted text-muted-foreground ring-1 ring-border',
                    className,
                )}
            >
                <Network className="size-2.5" />
            </span>
        );
    }

    if (/^[A-Z]{2}$/.test(upper_code) && upper_code !== 'UN' && !img_failed) {
        return (
            <img
                src={`/flags/${upper_code.toLowerCase()}.svg`}
                alt={title || upper_code}
                width={16}
                height={11}
                decoding="async"
                onError={() => {
                    set_failed_code(upper_code);
                }}
                className={cn(
                    'inline-block h-[11px] w-4 shrink-0 rounded-[2px] object-cover ring-1 ring-black/12 dark:ring-white/15',
                    className,
                )}
            />
        );
    }

    return (
        <span
            aria-label={title || '未知归属地'}
            className={cn(
                'inline-flex h-[11px] w-4 shrink-0 items-center justify-center rounded-[2px] bg-muted/70 text-muted-foreground/80 ring-1 ring-border/70',
                className,
            )}
        >
            <Globe className="size-2.5" />
        </span>
    );
});

interface GeoFlagIconProps {
    geo?: GeoInfo | null;
    ip?: string;
    className?: string;
}

/**
 * 带懒挂载详情 Tooltip 的紧凑国旗图标，空闲态零 Popper 实例开销且不改变行高。
 * @param props 归属地对象、关联 IP 与附加样式。
 * @returns 带 Tooltip 的国旗图标节点。
 */
export const GeoFlagIcon = memo(function GeoFlagIcon({ geo, ip, className }: GeoFlagIconProps) {
    const tip = format_geo_tooltip(geo, ip);
    if (!tip) {
        return <CountryFlag code={geo?.country_code} className={className} />;
    }

    return (
        <HoverTooltip content={tip}>
            <span className="inline-flex shrink-0 items-center">
                <CountryFlag code={geo?.country_code} title={tip} className={className} />
            </span>
        </HoverTooltip>
    );
});
