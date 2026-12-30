import type { ComponentProps } from 'react';
import { DropdownMenu as DropdownPrimitive } from 'radix-ui';
import StyleUtils from '@/lib/utils';

const { cn } = StyleUtils;

function DropdownMenu(props: ComponentProps<typeof DropdownPrimitive.Root>) {
    return <DropdownPrimitive.Root data-slot="dropdown-menu" {...props} />;
}

function DropdownMenuTrigger(props: ComponentProps<typeof DropdownPrimitive.Trigger>) {
    return <DropdownPrimitive.Trigger data-slot="dropdown-menu-trigger" {...props} />;
}

function DropdownMenuContent({ className, sideOffset = 6, ...props }: ComponentProps<typeof DropdownPrimitive.Content>) {
    return (
        <DropdownPrimitive.Portal>
            <DropdownPrimitive.Content
                data-slot="dropdown-menu-content"
                sideOffset={sideOffset}
                className={cn(
                    'z-50 min-w-[164px] overflow-hidden rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-lg outline-none',
                    className,
                )}
                {...props}
            />
        </DropdownPrimitive.Portal>
    );
}

function DropdownMenuItem({
    className,
    variant = 'default',
    ...props
}: ComponentProps<typeof DropdownPrimitive.Item> & { variant?: 'default' | 'destructive' }) {
    return (
        <DropdownPrimitive.Item
            data-slot="dropdown-menu-item"
            className={cn(
                'relative flex cursor-pointer items-center gap-2 rounded-md px-2.5 py-1.5 text-xs outline-none select-none transition-colors focus:bg-accent focus:text-accent-foreground data-[disabled]:pointer-events-none data-[disabled]:opacity-45 [&_svg]:size-3.5 [&_svg]:shrink-0',
                variant === 'destructive' && 'text-destructive focus:bg-destructive/10 focus:text-destructive',
                className,
            )}
            {...props}
        />
    );
}

function DropdownMenuLabel({ className, ...props }: ComponentProps<typeof DropdownPrimitive.Label>) {
    return (
        <DropdownPrimitive.Label
            data-slot="dropdown-menu-label"
            className={cn('px-2.5 py-1.5 text-[11px] font-medium text-muted-foreground', className)}
            {...props}
        />
    );
}

function DropdownMenuSeparator({ className, ...props }: ComponentProps<typeof DropdownPrimitive.Separator>) {
    return <DropdownPrimitive.Separator data-slot="dropdown-menu-separator" className={cn('-mx-1 my-1 h-px bg-border', className)} {...props} />;
}

export { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger };
