import { useEffect, useState, type FormEvent } from 'react';
import { Database, Loader2, Save, Zap } from 'lucide-react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import type { SettingsData } from '@/lib/types';

interface SettingsDialogProps {
    open: boolean;
    on_close: () => void;
    on_mutated: () => void;
}

/**
 * 系统参数与存储水位设置弹窗：支持在线修改新域名观察窗口、上传阈值、立即结束学习期、明细保留天数及数据库硬水位。
 * @param props 弹窗开关、关闭回调与保存后刷新通知。
 * @returns 设置弹窗组件。
 */
export function SettingsDialog({ open, on_close, on_mutated }: SettingsDialogProps) {
    const [settings, set_settings] = useState<SettingsData | null>(null);
    const [loading, set_loading] = useState(false);
    const [saving, set_saving] = useState(false);
    const [ending_warmup, set_ending_warmup] = useState(false);
    const [error_msg, set_error_msg] = useState('');

    const [window_hours, set_window_hours] = useState('168');
    const [threshold_mb, set_threshold_mb] = useState('5');
    const [retention_days, set_retention_days] = useState('180');
    const [max_db_mb, set_max_db_mb] = useState('8192');

    const sync_form_from_data = (data: SettingsData) => {
        set_settings(data);
        set_window_hours(String(data.alert_new_domain_window_hours));
        const mb_val = Number((data.alert_upload_threshold_bytes / (1024 * 1024)).toFixed(2));
        set_threshold_mb(String(mb_val));
        set_retention_days(String(data.retention_days));
        set_max_db_mb(String(data.max_db_size_mb));
    };

    useEffect(() => {
        if (!open) {
            return;
        }
        const controller = new AbortController();
        const fetch_settings = async () => {
            set_loading(true);
            set_error_msg('');
            const result = await ApiClient.get_settings(controller.signal);
            if (controller.signal.aborted) {
                return;
            }
            set_loading(false);
            if (result.code !== 0 || !result.data) {
                set_error_msg(result.msg);
                return;
            }
            sync_form_from_data(result.data);
        };
        void fetch_settings();
        return () => {
            controller.abort();
        };
    }, [open]);

    /**
     * 立即结束首次安装静默学习期，使新域名上传告警立刻生效。
     */
    const handle_end_warmup = async () => {
        if (ending_warmup || saving) {
            return;
        }
        set_ending_warmup(true);
        const result = await ApiClient.update_settings({ end_warmup_now: true });
        set_ending_warmup(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        sync_form_from_data(result.data);
        toast.success('静默学习期已结束，新域名上传告警实时生效');
        on_mutated();
    };

    /**
     * 校验并提交在线参数更新。
     * @param event 表单提交事件。
     */
    const handle_submit = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        if (saving) {
            return;
        }
        const parsed_hours = Number(window_hours);
        const parsed_mb = Number(threshold_mb);
        const parsed_days = Number(retention_days);
        const parsed_max_mb = Number(max_db_mb);

        if (!Number.isFinite(parsed_hours) || parsed_hours < 1 || parsed_hours > 8760) {
            toast.error('新域名观察窗口需在 1 ~ 8760 小时之间');
            return;
        }
        if (!Number.isFinite(parsed_mb) || parsed_mb <= 0 || parsed_mb > 10240) {
            toast.error('上传告警阈值需大于 0 MB');
            return;
        }
        if (!Number.isFinite(parsed_days) || parsed_days < 1 || parsed_days > 3650) {
            toast.error('保留天数需在 1 ~ 3650 天之间');
            return;
        }
        if (!Number.isFinite(parsed_max_mb) || parsed_max_mb < 64 || parsed_max_mb > 102400) {
            toast.error('数据库硬水位需在 64 ~ 102400 MB 之间');
            return;
        }

        set_saving(true);
        const result = await ApiClient.update_settings({
            alert_new_domain_window_hours: Math.round(parsed_hours),
            alert_upload_threshold_bytes: Math.max(1024, Math.round(parsed_mb * 1024 * 1024)),
            retention_days: Math.round(parsed_days),
            max_db_size_mb: Math.round(parsed_max_mb),
        });
        set_saving(false);

        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        sync_form_from_data(result.data);
        toast.success('系统参数已保存');
        on_mutated();
        on_close();
    };

    const max_bytes = settings ? settings.max_db_size_mb * 1024 * 1024 : 1;
    const usage_pct = settings && max_bytes > 0 ? Math.min(100, (settings.db_size_bytes / max_bytes) * 100) : 0;

    return (
        <Dialog
            open={open}
            onOpenChange={(next_open) => {
                if (!next_open && !saving) {
                    on_close();
                }
            }}
        >
            <DialogContent className="max-w-[490px]">
                <DialogHeader>
                    <DialogTitle>系统设置与存储水位</DialogTitle>
                    <DialogDescription>在线调整陌生新域名告警阈值与 SQLite 10 GB 预算滚动清理策略</DialogDescription>
                </DialogHeader>

                {loading && !settings ? (
                    <div className="space-y-3 py-4">
                        <div className="h-24 animate-pulse rounded-lg bg-muted" />
                        <div className="h-44 animate-pulse rounded-lg bg-muted" />
                    </div>
                ) : error_msg ? (
                    <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-xs text-destructive">{error_msg}</div>
                ) : settings ? (
                    <form onSubmit={handle_submit} className="space-y-4">
                        <div className="space-y-2.5 rounded-lg border border-border bg-muted/25 p-3.5">
                            <div className="flex items-center justify-between text-xs">
                                <span className="inline-flex items-center gap-1.5 font-medium text-foreground">
                                    <Database className="size-3.5 text-muted-foreground" />
                                    SQLite 磁盘占用（含 WAL）
                                </span>
                                <span className="font-mono tabular-nums">
                                    <strong>{FormatTools.format_bytes(settings.db_size_bytes)}</strong>
                                    <span className="text-muted-foreground"> / {settings.max_db_size_mb} MB</span>
                                </span>
                            </div>
                            <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                                <div
                                    style={{ width: `${Math.max(1, usage_pct).toFixed(1)}%` }}
                                    className="h-full rounded-full bg-foreground transition-all"
                                />
                            </div>
                            <div className="grid grid-cols-3 gap-2 pt-1 font-mono text-[11px] tabular-nums">
                                <div className="rounded border border-border/70 bg-background px-2 py-1.5">
                                    <div className="font-sans text-[10px] text-muted-foreground">连接明细行</div>
                                    <div className="mt-0.5 font-medium">{FormatTools.format_number(settings.connection_log_rows)}</div>
                                </div>
                                <div className="rounded border border-border/70 bg-background px-2 py-1.5">
                                    <div className="font-sans text-[10px] text-muted-foreground">小时聚合行</div>
                                    <div className="mt-0.5 font-medium">{FormatTools.format_number(settings.hourly_stat_rows)}</div>
                                </div>
                                <div className="rounded border border-border/70 bg-background px-2 py-1.5">
                                    <div className="font-sans text-[10px] text-muted-foreground">域名档案数</div>
                                    <div className="mt-0.5 font-medium">{FormatTools.format_number(settings.domain_profile_rows)}</div>
                                </div>
                            </div>
                        </div>

                        <div className="flex items-center justify-between gap-3 rounded-lg border border-border px-3.5 py-2.5 text-xs">
                            <div className="min-w-0">
                                <div className="font-medium text-foreground">首日静默基线学习期</div>
                                <div className="mt-0.5 text-[11px] text-muted-foreground">
                                    {settings.warmup_remaining_secs > 0
                                        ? `学习期内仅建立域名基线不弹告警（${FormatTools.format_warmup_remaining(settings.warmup_remaining_secs)}）`
                                        : '学习期已结束，陌生新域名上传检测实时生效中'}
                                </div>
                            </div>
                            {settings.warmup_remaining_secs > 0 && (
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="xs"
                                    disabled={ending_warmup}
                                    onClick={() => {
                                        void handle_end_warmup();
                                    }}
                                >
                                    {ending_warmup ? <Loader2 className="size-3 animate-spin" /> : <Zap className="size-3" />}
                                    立即结束学习期
                                </Button>
                            )}
                        </div>

                        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                            <div className="space-y-1.5">
                                <Label htmlFor="setting-window-hours">新域名观察窗口（小时）</Label>
                                <Input
                                    id="setting-window-hours"
                                    type="number"
                                    min={1}
                                    max={8760}
                                    value={window_hours}
                                    onChange={(event) => {
                                        set_window_hours(event.target.value);
                                    }}
                                    className="h-8 font-mono text-xs tabular-nums"
                                />
                                <p className="text-[11px] text-muted-foreground">默认 168 小时（7 天内首次出现视为新域名）</p>
                            </div>

                            <div className="space-y-1.5">
                                <Label htmlFor="setting-threshold-mb">单新域名上传告警阈值（MB）</Label>
                                <Input
                                    id="setting-threshold-mb"
                                    type="number"
                                    step="0.5"
                                    min={0.1}
                                    max={10240}
                                    value={threshold_mb}
                                    onChange={(event) => {
                                        set_threshold_mb(event.target.value);
                                    }}
                                    className="h-8 font-mono text-xs tabular-nums"
                                />
                                <p className="text-[11px] text-muted-foreground">新域名累计上传达到该体积触发面板告警</p>
                            </div>

                            <div className="space-y-1.5">
                                <Label htmlFor="setting-retention-days">连接明细保留天数</Label>
                                <Input
                                    id="setting-retention-days"
                                    type="number"
                                    min={1}
                                    max={3650}
                                    value={retention_days}
                                    onChange={(event) => {
                                        set_retention_days(event.target.value);
                                    }}
                                    className="h-8 font-mono text-xs tabular-nums"
                                />
                                <p className="text-[11px] text-muted-foreground">小时统计与域名档案永久保留不受影响</p>
                            </div>

                            <div className="space-y-1.5">
                                <Label htmlFor="setting-max-db-mb">数据库硬水位上限（MB）</Label>
                                <Input
                                    id="setting-max-db-mb"
                                    type="number"
                                    min={64}
                                    max={102400}
                                    value={max_db_mb}
                                    onChange={(event) => {
                                        set_max_db_mb(event.target.value);
                                    }}
                                    className="h-8 font-mono text-xs tabular-nums"
                                />
                                <p className="text-[11px] text-muted-foreground">默认 8192 MB（预留 WAL 余量确保 &lt;= 10 GB）</p>
                            </div>
                        </div>

                        <DialogFooter className="pt-2">
                            <Button type="button" variant="outline" size="sm" onClick={on_close} disabled={saving}>
                                取消
                            </Button>
                            <Button type="submit" size="sm" disabled={saving}>
                                {saving ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                                保存参数
                            </Button>
                        </DialogFooter>
                    </form>
                ) : null}
            </DialogContent>
        </Dialog>
    );
}
