import type { ComponentProps } from 'react';
import { cva, type VariantProps } from 'class-variance-authority';
import StyleUtils from '@/lib/utils';

const { cn } = StyleUtils;

const badge_variants = cva(
    'inline-flex shrink-0 items-center gap-1 rounded-[5px] border px-1.5 py-0.5 text-[11px] leading-none font-medium whitespace-nowrap transition-colors',
    {
        variants: {
            variant: {
                default: 'border-transparent bg-primary text-primary-foreground',
                muted: 'border-border/80 bg-muted text-muted-foreground',
                outline: 'border-border bg-transparent text-foreground',
                amber: 'border-amber-500/30 bg-amber-500/10 text-amber-700 dark:text-amber-400',
                emerald: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400',
                destructive: 'border-destructive/30 bg-destructive/10 text-destructive',
            },
        },
        defaultVariants: {
            variant: 'muted',
        },
    },
);

type BadgeProps = ComponentProps<'span'> & VariantProps<typeof badge_variants>;

function Badge({ className, variant, ...props }: BadgeProps) {
    return <span data-slot="badge" className={cn(badge_variants({ variant, className }))} {...props} />;
}

export { Badge, badge_variants };
