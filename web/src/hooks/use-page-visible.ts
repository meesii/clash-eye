import { useEffect, useState } from 'react';

/**
 * 监听浏览器标签页可见性（`document.visibilityState`）：当标签页切到后台或最小化时返回 `false`，用于暂停高频轮询定时器并在切回前台时立即恢复。
 * @returns 当前页面是否处于前台可见状态。
 */
export function usePageVisible(): boolean {
    const [visible, set_visible] = useState<boolean>(() => {
        if (typeof document === 'undefined') {
            return true;
        }
        return document.visibilityState !== 'hidden';
    });

    useEffect(() => {
        const handle_visibility_change = () => {
            set_visible(document.visibilityState !== 'hidden');
        };
        document.addEventListener('visibilitychange', handle_visibility_change);
        return () => {
            document.removeEventListener('visibilitychange', handle_visibility_change);
        };
    }, []);

    return visible;
}
