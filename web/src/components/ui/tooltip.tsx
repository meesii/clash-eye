import {
    cloneElement,
    isValidElement,
    useCallback,
    useEffect,
    useLayoutEffect,
    useRef,
    useState,
    type ComponentProps,
    type FocusEvent,
    type PointerEvent,
    type ReactElement,
    type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';
import { Tooltip as TooltipPrimitive } from 'radix-ui';
import StyleUtils from '@/lib/utils';

const { cn } = StyleUtils;

const HOVER_DELAY_MS = 180;

type TooltipSide = ComponentProps<typeof TooltipPrimitive.Content>['side'];

function TooltipProvider({ delayDuration = 180, ...props }: ComponentProps<typeof TooltipPrimitive.Provider>) {
    return <TooltipPrimitive.Provider delayDuration={delayDuration} {...props} />;
}

function Tooltip(props: ComponentProps<typeof TooltipPrimitive.Root>) {
    return <TooltipPrimitive.Root data-slot="tooltip" {...props} />;
}

function TooltipTrigger(props: ComponentProps<typeof TooltipPrimitive.Trigger>) {
    return <TooltipPrimitive.Trigger data-slot="tooltip-trigger" {...props} />;
}

function TooltipContent({ className, sideOffset = 6, children, ...props }: ComponentProps<typeof TooltipPrimitive.Content>) {
    return (
        <TooltipPrimitive.Portal>
            <TooltipPrimitive.Content
                data-slot="tooltip-content"
                sideOffset={sideOffset}
                className={cn(
                    'z-[70] max-w-[420px] break-all whitespace-pre-wrap rounded-md bg-primary px-2.5 py-1.5 text-[11px] leading-snug font-medium text-primary-foreground shadow-md',
                    className,
                )}
                {...props}
            >
                {children}
            </TooltipPrimitive.Content>
        </TooltipPrimitive.Portal>
    );
}

interface FloatingTooltipBubbleProps {
    anchor_el: HTMLElement | null;
    side?: TooltipSide;
    side_offset?: number;
    children: ReactNode;
}

/**
 * 零重挂载轻量级 Portal 悬浮气泡：直接基于锚点 `getBoundingClientRect()` 在 `useLayoutEffect` 中完成视口边界翻转与钳制，
 * 避免条件包裹 `<TooltipTrigger>` 导致触发器 DOM 在点击瞬间卸载重挂载而吞掉 `click` 事件。
 * @param props 锚点 DOM 引用、方向与提示内容。
 * @returns 挂载于 `document.body` 的只读提示层。
 */
function FloatingTooltipBubble({
    anchor_el,
    side = 'top',
    side_offset = 6,
    children,
}: FloatingTooltipBubbleProps) {
    const bubble_ref = useRef<HTMLDivElement | null>(null);
    const [coords, set_coords] = useState<{ left: number; top: number; ready: boolean }>({
        left: 0,
        top: 0,
        ready: false,
    });

    useLayoutEffect(() => {
        const bubble_el = bubble_ref.current;
        if (!anchor_el || !bubble_el || !anchor_el.isConnected) {
            return;
        }
        const anchor_rect = anchor_el.getBoundingClientRect();
        const tip_rect = bubble_el.getBoundingClientRect();
        const viewport_w = window.innerWidth;
        const viewport_h = window.innerHeight;
        const edge_pad = 8;

        let resolved_side = side;
        if (side === 'top' && anchor_rect.top - tip_rect.height - side_offset < edge_pad) {
            resolved_side = 'bottom';
        } else if (side === 'bottom' && anchor_rect.bottom + tip_rect.height + side_offset > viewport_h - edge_pad) {
            resolved_side = 'top';
        } else if (side === 'left' && anchor_rect.left - tip_rect.width - side_offset < edge_pad) {
            resolved_side = 'right';
        } else if (side === 'right' && anchor_rect.right + tip_rect.width + side_offset > viewport_w - edge_pad) {
            resolved_side = 'left';
        }

        let left = anchor_rect.left + anchor_rect.width / 2 - tip_rect.width / 2;
        let top = anchor_rect.top - tip_rect.height - side_offset;

        if (resolved_side === 'bottom') {
            top = anchor_rect.bottom + side_offset;
        } else if (resolved_side === 'left') {
            left = anchor_rect.left - tip_rect.width - side_offset;
            top = anchor_rect.top + anchor_rect.height / 2 - tip_rect.height / 2;
        } else if (resolved_side === 'right') {
            left = anchor_rect.right + side_offset;
            top = anchor_rect.top + anchor_rect.height / 2 - tip_rect.height / 2;
        }

        const clamped_left = Math.max(
            edge_pad,
            Math.min(left, Math.max(edge_pad, viewport_w - tip_rect.width - edge_pad)),
        );
        const clamped_top = Math.max(
            edge_pad,
            Math.min(top, Math.max(edge_pad, viewport_h - tip_rect.height - edge_pad)),
        );

        set_coords({ left: clamped_left, top: clamped_top, ready: true });
    }, [anchor_el, children, side, side_offset]);

    if (typeof document === 'undefined' || !anchor_el) {
        return null;
    }

    return createPortal(
        <div
            ref={bubble_ref}
            role="tooltip"
            data-slot="tooltip-content"
            style={{
                position: 'fixed',
                left: `${coords.left}px`,
                top: `${coords.top}px`,
                visibility: coords.ready ? 'visible' : 'hidden',
            }}
            className="pointer-events-none z-[70] max-w-[420px] break-all whitespace-pre-wrap rounded-md bg-primary px-2.5 py-1.5 text-[11px] leading-snug font-medium text-primary-foreground shadow-md"
        >
            {children}
        </div>,
        document.body,
    );
}

interface OverflowTooltipProps {
    text: string;
    tooltip_text?: ReactNode;
    always?: boolean;
    className?: string;
    side?: TooltipSide;
}

/**
 * 按需懒挂载单行省略文本组件：空闲态仅渲染单个原生 `<span>`（零 Popper/Portal 实例开销）；
 * 悬停且文本发生截断时通过同级 `createPortal` 弹出提示，确保 `<span>` 节点恒定不重挂载、不丢失外层按钮点击事件。
 * @param props 文本内容、可选自定义提示内容与样式。
 * @returns 高性能单行截断节点。
 */
function OverflowTooltip({ text, tooltip_text, always = false, className, side = 'top' }: OverflowTooltipProps) {
    const span_ref = useRef<HTMLSpanElement | null>(null);
    const timer_ref = useRef<number | null>(null);
    const [open, set_open] = useState(false);

    const clear_hover_timer = useCallback(() => {
        if (timer_ref.current !== null) {
            window.clearTimeout(timer_ref.current);
            timer_ref.current = null;
        }
    }, []);

    const handle_deactivate = useCallback(() => {
        clear_hover_timer();
        set_open(false);
    }, [clear_hover_timer]);

    useEffect(() => {
        return () => {
            clear_hover_timer();
        };
    }, [clear_hover_timer]);

    useEffect(() => {
        if (!open) {
            return;
        }
        window.addEventListener('scroll', handle_deactivate, { capture: true, passive: true });
        return () => {
            window.removeEventListener('scroll', handle_deactivate, { capture: true });
        };
    }, [handle_deactivate, open]);

    const handle_activate = () => {
        if (!text) {
            return;
        }
        const el = span_ref.current;
        if (!always && (!el || el.scrollWidth <= el.clientWidth + 1)) {
            return;
        }
        clear_hover_timer();
        timer_ref.current = window.setTimeout(() => {
            timer_ref.current = null;
            set_open(true);
        }, HOVER_DELAY_MS);
    };

    return (
        <>
            <span
                ref={span_ref}
                onPointerEnter={handle_activate}
                onPointerLeave={handle_deactivate}
                onPointerDown={clear_hover_timer}
                onFocus={handle_activate}
                onBlur={handle_deactivate}
                className={cn('block min-w-0 truncate', className)}
            >
                {text}
            </span>
            {open ? (
                <FloatingTooltipBubble anchor_el={span_ref.current} side={side}>
                    {tooltip_text || text}
                </FloatingTooltipBubble>
            ) : null}
        </>
    );
}

interface HoverTooltipProps {
    content: ReactNode;
    side?: TooltipSide;
    children: ReactElement<Record<string, unknown>>;
}

/**
 * 面向操作按钮与图标的零重挂载懒加载 Tooltip：
 * 触发器子元素固定位于 Fragment 首位永不重挂载，保证在任意悬停时机点击均 100% 首次响应。
 * @param props 提示文案、弹出方向与单个触发器子元素。
 * @returns 零空闲开销且点击稳定的 Tooltip 包装节点。
 */
function HoverTooltip({ content, side = 'top', children }: HoverTooltipProps) {
    const anchor_ref = useRef<HTMLElement | null>(null);
    const timer_ref = useRef<number | null>(null);
    const [open, set_open] = useState(false);

    const clear_hover_timer = useCallback(() => {
        if (timer_ref.current !== null) {
            window.clearTimeout(timer_ref.current);
            timer_ref.current = null;
        }
    }, []);

    const close_now = useCallback(() => {
        clear_hover_timer();
        set_open(false);
    }, [clear_hover_timer]);

    useEffect(() => {
        return () => {
            clear_hover_timer();
        };
    }, [clear_hover_timer]);

    useEffect(() => {
        if (!open) {
            return;
        }
        window.addEventListener('scroll', close_now, { capture: true, passive: true });
        return () => {
            window.removeEventListener('scroll', close_now, { capture: true });
        };
    }, [close_now, open]);

    if (!content || !isValidElement(children)) {
        return children;
    }

    const child_props = children.props as {
        onPointerEnter?: (event: PointerEvent<HTMLElement>) => void;
        onPointerLeave?: (event: PointerEvent<HTMLElement>) => void;
        onPointerDown?: (event: PointerEvent<HTMLElement>) => void;
        onFocus?: (event: FocusEvent<HTMLElement>) => void;
        onBlur?: (event: FocusEvent<HTMLElement>) => void;
    };

    const start_open = () => {
        clear_hover_timer();
        timer_ref.current = window.setTimeout(() => {
            timer_ref.current = null;
            set_open(true);
        }, HOVER_DELAY_MS);
    };

    const enhanced_child = cloneElement(children, {
        onPointerEnter: (event: PointerEvent<HTMLElement>) => {
            child_props.onPointerEnter?.(event);
            anchor_ref.current = event.currentTarget;
            start_open();
        },
        onPointerLeave: (event: PointerEvent<HTMLElement>) => {
            child_props.onPointerLeave?.(event);
            close_now();
        },
        onPointerDown: (event: PointerEvent<HTMLElement>) => {
            child_props.onPointerDown?.(event);
            clear_hover_timer();
        },
        onFocus: (event: FocusEvent<HTMLElement>) => {
            child_props.onFocus?.(event);
            anchor_ref.current = event.currentTarget;
            start_open();
        },
        onBlur: (event: FocusEvent<HTMLElement>) => {
            child_props.onBlur?.(event);
            close_now();
        },
    });

    return (
        <>
            {enhanced_child}
            {open ? (
                <FloatingTooltipBubble anchor_el={anchor_ref.current} side={side}>
                    {content}
                </FloatingTooltipBubble>
            ) : null}
        </>
    );
}

export { HoverTooltip, OverflowTooltip, Tooltip, TooltipContent, TooltipProvider, TooltipTrigger };
