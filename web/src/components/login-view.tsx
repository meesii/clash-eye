import { useState, type FormEvent } from 'react';
import { Eye, EyeOff, Loader2, Moon, Sun, X } from 'lucide-react';
import { EyeBrandMark } from '@/components/app-header';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import ApiClient from '@/lib/api';
import type { SessionInfo } from '@/lib/types';

interface LoginViewProps {
    dark: boolean;
    on_toggle_theme: () => void;
    expired_notice: boolean;
    on_success: (session: SessionInfo) => void;
}

/**
 * 极简居中黑白灰密码登录卡片，输入独立面板密码回车即可认证。
 * @param props 主题状态、会话过期提示及登录成功回调。
 * @returns 登录页面。
 */
export function LoginView({ dark, on_toggle_theme, expired_notice, on_success }: LoginViewProps) {
    const [password, set_password] = useState('');
    const [show_password, set_show_password] = useState(false);
    const [submitting, set_submitting] = useState(false);
    const [error_msg, set_error_msg] = useState('');

    /**
     * 提交面板密码并更新父级会话信息。
     * @param event 表单提交事件。
     */
    const handle_submit = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        if (submitting || !password) {
            return;
        }
        set_submitting(true);
        set_error_msg('');
        const result = await ApiClient.login(password);
        set_submitting(false);

        if (result.code !== 0 || !result.data) {
            set_error_msg(result.msg || '登录验证失败');
            return;
        }

        on_success(result.data);
    };

    return (
        <div className="flex min-h-dvh flex-col items-center justify-center bg-background px-3 py-8 sm:px-4 sm:py-10">
            <div className="w-full max-w-[348px] space-y-6">
                <div className="flex flex-col items-center text-center">
                    <EyeBrandMark className="mb-3 size-11" />
                    <h1 className="text-lg font-semibold tracking-tight">clash-eye</h1>
                    <p className="mt-1 text-xs text-muted-foreground">OpenWrt / Mihomo 流量采集与安全审计</p>
                </div>

                <div className="rounded-xl border border-border bg-card p-5 shadow-xs sm:p-6">
                    <form onSubmit={handle_submit} className="space-y-4">
                        <div className="space-y-1.5">
                            <Label htmlFor="login-password">审计面板密码</Label>
                            <div className="relative">
                                <Input
                                    id="login-password"
                                    type={show_password ? 'text' : 'password'}
                                    autoComplete="current-password"
                                    autoFocus
                                    placeholder="输入独立面板密码"
                                    required
                                    maxLength={128}
                                    value={password}
                                    disabled={submitting}
                                    className="pr-16"
                                    onChange={(event) => {
                                        set_password(event.target.value);
                                        if (error_msg) {
                                            set_error_msg('');
                                        }
                                    }}
                                />
                                <div className="absolute top-1/2 right-2 flex -translate-y-1/2 items-center gap-1">
                                    {password.length > 0 && !submitting && (
                                        <button
                                            type="button"
                                            tabIndex={-1}
                                            aria-label="清空密码"
                                            onClick={() => {
                                                set_password('');
                                                set_error_msg('');
                                            }}
                                            className="inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                                        >
                                            <X className="size-3.5" />
                                        </button>
                                    )}
                                    <button
                                        type="button"
                                        tabIndex={-1}
                                        aria-label={show_password ? '隐藏密码' : '显示密码'}
                                        onClick={() => {
                                            set_show_password((prev) => {
                                                return !prev;
                                            });
                                        }}
                                        className="inline-flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:text-foreground"
                                    >
                                        {show_password ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
                                    </button>
                                </div>
                            </div>
                        </div>

                        {expired_notice && !error_msg && (
                            <p className="rounded-md border border-border bg-muted/60 px-3 py-2 text-xs text-muted-foreground">
                                登录会话已过期，请重新输入面板密码
                            </p>
                        )}

                        {error_msg && (
                            <p role="alert" className="rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive">
                                {error_msg}
                            </p>
                        )}

                        <Button type="submit" className="w-full" disabled={submitting || !password}>
                            {submitting ? (
                                <>
                                    <Loader2 className="size-4 animate-spin" />
                                    正在验证
                                </>
                            ) : (
                                '进入审计工作台'
                            )}
                        </Button>
                    </form>
                </div>

                <div className="flex justify-center">
                    <Button type="button" variant="ghost" size="xs" onClick={on_toggle_theme} className="text-muted-foreground">
                        {dark ? <Sun className="size-3.5" /> : <Moon className="size-3.5" />}
                        {dark ? '切换浅色主题' : '切换深色主题'}
                    </Button>
                </div>
            </div>
        </div>
    );
}
