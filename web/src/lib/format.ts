import type { TrustStatus } from '@/lib/types';

const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB'];
const NUMBER_FORMATTER = new Intl.NumberFormat('en-US');
const TIME_CACHE_LIMIT = 512;
const full_time_cache = new Map<string, string>();
const short_time_cache = new Map<number, string>();

function pad_two(val: number): string {
    return val < 10 ? `0${val}` : String(val);
}

const FormatTools = {
    trust_labels: {
        unknown: '未确认',
        trusted: '可信',
        suspicious: '可疑',
    } as Record<TrustStatus, string>,

    /**
     * 将字节数格式化为紧凑且适合等宽对齐的容量字符串。
     * @param bytes 原始字节数。
     * @returns 格式化容量（如 `0 B`、`412.5 KB`、`1.28 GB`）。
     */
    format_bytes(bytes: number | null | undefined): string {
        if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes <= 0) {
            return '0 B';
        }
        if (bytes < 1024) {
            return `${Math.round(bytes)} B`;
        }
        let unit_index = 0;
        let scaled = bytes;
        while (scaled >= 1024 && unit_index < BYTE_UNITS.length - 1) {
            scaled /= 1024;
            unit_index += 1;
        }
        const precision = unit_index >= 3 ? 2 : scaled >= 100 ? 0 : 1;
        return `${scaled.toFixed(precision)} ${BYTE_UNITS[unit_index]}`;
    },

    /**
     * 将每秒字节数格式化为实时速率文本。
     * @param bps 每秒字节数。
     * @returns 速率文本（如 `0 B/s`、`18.4 KB/s`）。
     */
    format_speed(bps: number | null | undefined): string {
        if (bps === null || bps === undefined || !Number.isFinite(bps) || bps <= 0) {
            return '0 B/s';
        }
        return `${FormatTools.format_bytes(bps)}/s`;
    },

    /**
     * 将整数格式化为带千分位分隔符的字符串。
     * @param value 数值。
     * @returns 千分位数字文本。
     */
    format_number(value: number | null | undefined): string {
        if (value === null || value === undefined || !Number.isFinite(value)) {
            return '0';
        }
        return NUMBER_FORMATTER.format(Math.round(value));
    },

    /**
     * 格式化域名上/下行流量比例，便于快速定位异常外传域名。
     * @param ratio 后端计算的 `upload_ratio`。
     * @param upload_bytes 可选上传字节数。
     * @param download_bytes 可选下载字节数。
     * @returns 比例文本（如 `0.52x`、`纯上行`）。
     */
    format_ratio(ratio: number | null | undefined, upload_bytes?: number, download_bytes?: number): string {
        if (upload_bytes !== undefined && upload_bytes <= 0) {
            return '0.00x';
        }
        if (upload_bytes !== undefined && download_bytes !== undefined && upload_bytes > 0 && download_bytes <= 0) {
            return '纯上行';
        }
        if (ratio === null || ratio === undefined || !Number.isFinite(ratio) || ratio <= 0) {
            return '0.00x';
        }
        if (ratio >= 99.9) {
            return '99+x';
        }
        return `${ratio.toFixed(2)}x`;
    },

    /**
     * 使用原生 Date 算术与有界内存缓存将 Unix 秒时间戳快速格式化为本地日期时间字符串。
     * @param unix_secs Unix 秒时间戳。
     * @param with_seconds 是否包含秒。
     * @returns 日期时间文本，无效值返回短横线。
     */
    format_time(unix_secs: number | null | undefined, with_seconds = false): string {
        if (!unix_secs || !Number.isFinite(unix_secs) || unix_secs <= 0) {
            return '—';
        }
        const whole_secs = Math.floor(unix_secs);
        const cache_key = with_seconds ? `${whole_secs}:1` : `${whole_secs}:0`;
        const hit = full_time_cache.get(cache_key);
        if (hit !== undefined) {
            return hit;
        }

        const date = new Date(whole_secs * 1000);
        const ts_ms = date.getTime();
        if (Number.isNaN(ts_ms)) {
            return '—';
        }

        const base = `${date.getFullYear()}-${pad_two(date.getMonth() + 1)}-${pad_two(date.getDate())} ${pad_two(date.getHours())}:${pad_two(date.getMinutes())}`;
        const formatted = with_seconds ? `${base}:${pad_two(date.getSeconds())}` : base;

        if (full_time_cache.size >= TIME_CACHE_LIMIT) {
            full_time_cache.clear();
        }
        full_time_cache.set(cache_key, formatted);
        return formatted;
    },

    /**
     * 将 Unix 秒级时间戳快速格式化为紧凑的月-日 时:分:秒格式，适合连接明细高频列表。
     * @param unix_secs Unix 秒时间戳。
     * @returns 紧凑时间文本。
     */
    format_short_time(unix_secs: number | null | undefined): string {
        if (!unix_secs || !Number.isFinite(unix_secs) || unix_secs <= 0) {
            return '—';
        }
        const whole_secs = Math.floor(unix_secs);
        const hit = short_time_cache.get(whole_secs);
        if (hit !== undefined) {
            return hit;
        }

        const date = new Date(whole_secs * 1000);
        if (Number.isNaN(date.getTime())) {
            return '—';
        }

        const formatted = `${pad_two(date.getMonth() + 1)}-${pad_two(date.getDate())} ${pad_two(date.getHours())}:${pad_two(date.getMinutes())}:${pad_two(date.getSeconds())}`;
        if (short_time_cache.size >= TIME_CACHE_LIMIT) {
            short_time_cache.clear();
        }
        short_time_cache.set(whole_secs, formatted);
        return formatted;
    },

    /**
     * 将 Unix 秒级时间戳转换为相对当前时间的简短语义文本。
     * @param unix_secs Unix 秒时间戳。
     * @returns 如 `刚刚`、`3 分钟前`、`2 天前`。
     */
    format_relative(unix_secs: number | null | undefined): string {
        if (!unix_secs || !Number.isFinite(unix_secs) || unix_secs <= 0) {
            return '—';
        }
        const now_secs = Math.floor(Date.now() / 1000);
        const diff_secs = Math.max(0, now_secs - Math.floor(unix_secs));
        if (diff_secs < 5) {
            return '刚刚';
        }
        if (diff_secs < 60) {
            return `${diff_secs} 秒前`;
        }
        if (diff_secs < 3600) {
            return `${Math.floor(diff_secs / 60)} 分钟前`;
        }
        if (diff_secs < 86400) {
            return `${Math.floor(diff_secs / 3600)} 小时前`;
        }
        return `${Math.floor(diff_secs / 86400)} 天前`;
    },

    /**
     * 将剩余秒数格式化为静默学习期倒计时描述。
     * @param remaining_secs 剩余秒数。
     * @returns 剩余时间说明。
     */
    format_warmup_remaining(remaining_secs: number | null | undefined): string {
        if (!remaining_secs || remaining_secs <= 0) {
            return '学习期已结束';
        }
        const hours = Math.floor(remaining_secs / 3600);
        const minutes = Math.max(1, Math.ceil((remaining_secs % 3600) / 60));
        if (hours > 0) {
            return `剩 ${hours} 小时 ${minutes === 60 ? 0 : minutes} 分钟`;
        }
        return `剩 ${minutes} 分钟`;
    },

    /**
     * 将内部订阅/出站归属标识映射为用户可读标签。
     * @param provider_name 后端 `provider_name` 字段。
     * @returns 展示名称。
     */
    provider_label(provider_name: string | null | undefined): string {
        if (!provider_name) {
            return '未归属';
        }
        const normalized = provider_name.toLowerCase();
        if (normalized === 'local') {
            return '自建节点';
        }
        if (normalized === 'direct') {
            return '直连 DIRECT';
        }
        if (normalized === 'reject') {
            return '拦截 REJECT';
        }
        return provider_name;
    },

    /**
     * 复制文本到系统剪贴板。
     * @param text 待复制内容。
     * @returns 复制成功返回 true。
     */
    async copy_text(text: string): Promise<boolean> {
        if (!navigator.clipboard) {
            return false;
        }
        try {
            await navigator.clipboard.writeText(text);
            return true;
        } catch {
            return false;
        }
    },
};

export default FormatTools;
