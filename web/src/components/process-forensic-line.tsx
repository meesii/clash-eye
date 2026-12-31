import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { Check, Copy } from 'lucide-react';
import { toast } from 'sonner';
import { HoverTooltip, OverflowTooltip } from '@/components/ui/tooltip';
import StyleUtils from '@/lib/utils';

const { cn } = StyleUtils;

/**
 * 兼容 HTTPS 安全上下文与局域网 HTTP（如 `http://192.168.1.100:18888`）的剪贴板写入工具。
 * @param text 待复制的完整文本。
 * @returns 是否成功写入系统剪贴板。
 */
async function copy_text_safely(text: string): Promise<boolean> {
    if (typeof navigator !== 'undefined' && navigator.clipboard && window.isSecureContext) {
        try {
            await navigator.clipboard.writeText(text);
            return true;
        } catch {
            // 回退至隐藏 textarea 复制方案
        }
    }

    if (typeof document === 'undefined') {
        return false;
    }

    const active_el = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', 'true');
    textarea.style.position = 'fixed';
    textarea.style.left = '-9999px';
    textarea.style.top = '0';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);

    let copied = false;
    try {
        textarea.focus();
        textarea.select();
        copied = document.execCommand('copy');
    } catch {
        copied = false;
    } finally {
        document.body.removeChild(textarea);
        if (active_el && active_el.isConnected) {
            active_el.focus({ preventScroll: true });
        }
    }

    return copied;
}

interface ProcessForensicLineProps {
    process_name: string | null;
    process_path: string | null;
    display_prefix?: string;
    empty_text: string;
    extra_header?: string;
    className?: string;
}

/**
 * 单行进程名称展示 + 悬浮完整取证气泡 + 一键复制完整路径/命令行/父进程链图标按钮。
 * @param props 进程名称、多行取证详情、空状态文案及可选附加头部信息。
 * @returns 固定 16px 行高的进程信息行组件。
 */
export function ProcessForensicLine({
    process_name,
    process_path,
    display_prefix = '',
    empty_text,
    extra_header,
    className,
}: ProcessForensicLineProps) {
    const [copied, set_copied] = useState(false);
    const timer_ref = useRef<number | null>(null);

    useEffect(() => {
        return () => {
            if (timer_ref.current !== null) {
                window.clearTimeout(timer_ref.current);
            }
        };
    }, []);

    if (!process_name) {
        return (
            <OverflowTooltip
                text={empty_text}
                className={cn('h-4 font-mono text-[11px] leading-4 text-muted-foreground', className)}
            />
        );
    }

    const display_text = `${display_prefix}${process_name}`;
    const base_detail = process_path || `进程: ${process_name}`;
    const full_forensic_text = extra_header ? `${extra_header}\n${base_detail}` : base_detail;

    const handle_copy = async (event: MouseEvent<HTMLButtonElement>) => {
        event.stopPropagation();
        event.preventDefault();
        const ok = await copy_text_safely(full_forensic_text);
        if (!ok) {
            toast.error('复制失败，请检查浏览器剪贴板权限');
            return;
        }
        set_copied(true);
        toast.success('已复制进程取证详情');
        if (timer_ref.current !== null) {
            window.clearTimeout(timer_ref.current);
        }
        timer_ref.current = window.setTimeout(() => {
            set_copied(false);
            timer_ref.current = null;
        }, 1500);
    };

    return (
        <div className={cn('flex h-4 max-w-full min-w-0 items-center gap-1 leading-4', className)}>
            <OverflowTooltip
                text={display_text}
                tooltip_text={full_forensic_text}
                always
                className="h-4 min-w-0 font-mono text-[11px] leading-4 text-foreground/80"
            />
            <HoverTooltip content={copied ? '已复制' : '复制完整进程详情'}>
                <button
                    type="button"
                    aria-label="复制完整进程详情"
                    onClick={(event) => {
                        void handle_copy(event);
                    }}
                    className={cn(
                        'inline-flex size-4 shrink-0 items-center justify-center rounded transition-colors',
                        copied
                            ? 'text-emerald-600 dark:text-emerald-400'
                            : 'text-muted-foreground/70 hover:bg-muted hover:text-foreground',
                    )}
                >
                    {copied ? <Check className="size-3" /> : <Copy className="size-2.5" />}
                </button>
            </HoverTooltip>
        </div>
    );
}
