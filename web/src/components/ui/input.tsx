import { useRef, type ComponentProps, type KeyboardEvent } from 'react';
import { X } from 'lucide-react';
import StyleUtils from '@/lib/utils';

const { cn } = StyleUtils;

interface InputProps extends ComponentProps<'input'> {
    on_clear?: () => void;
    wrapper_class_name?: string;
}

/**
 * 极简文本输入组件；当传入 `on_clear` 且内容非空时，自动在右侧展示清空 `X` 按钮并支持 `Esc` 快捷清空。
 * @param props 原生 input 属性及可选清空回调。
 * @returns 输入框组件。
 */
function Input({ className, type, on_clear, wrapper_class_name, value, disabled, ref, onKeyDown, ...props }: InputProps) {
    const inner_ref = useRef<HTMLInputElement | null>(null);
    const has_value = value !== undefined && value !== null && String(value).length > 0;
    const show_clear = Boolean(on_clear && has_value && !disabled);

    const assign_ref = (node: HTMLInputElement | null) => {
        inner_ref.current = node;
        if (typeof ref === 'function') {
            ref(node);
        } else if (ref) {
            ref.current = node;
        }
    };

    const handle_key_down = (event: KeyboardEvent<HTMLInputElement>) => {
        if (event.key === 'Escape' && show_clear && on_clear) {
            event.preventDefault();
            event.stopPropagation();
            on_clear();
        }
        if (onKeyDown) {
            onKeyDown(event);
        }
    };

    const input_element = (
        <input
            ref={assign_ref}
            type={type}
            value={value}
            disabled={disabled}
            onKeyDown={handle_key_down}
            data-slot="input"
            className={cn(
                'flex h-9 w-full min-w-0 rounded-md border border-input bg-background px-3 py-1 text-base shadow-xs transition-colors outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50 sm:text-sm',
                on_clear && 'pr-7',
                className,
            )}
            {...props}
        />
    );

    if (!on_clear) {
        return input_element;
    }

    return (
        <div className={cn('relative flex w-full min-w-0 items-center', wrapper_class_name)}>
            {input_element}
            {show_clear && (
                <button
                    type="button"
                    tabIndex={-1}
                    aria-label="清空输入内容"
                    onClick={() => {
                        on_clear();
                        inner_ref.current?.focus();
                    }}
                    className="absolute right-1.5 inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                >
                    <X className="size-3.5" />
                </button>
            )}
        </div>
    );
}

export { Input };
