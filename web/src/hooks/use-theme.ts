import { useEffect, useState } from 'react';

const THEME_STORAGE_KEY = 'ce_theme';

/**
 * 管理浅色与深色双主题切换，并持久化至 localStorage 与 html 根节点的 dark 类。
 * @returns 当前是否深色主题与切换回调。
 */
export function useTheme() {
    const [dark, set_dark] = useState<boolean>(() => {
        return document.documentElement.classList.contains('dark');
    });

    useEffect(() => {
        document.documentElement.classList.toggle('dark', dark);
        try {
            localStorage.setItem(THEME_STORAGE_KEY, dark ? 'dark' : 'light');
        } catch {
            // 忽略隐私模式或受限存储写入异常
        }
    }, [dark]);

    const toggle_theme = () => {
        set_dark((prev) => {
            return !prev;
        });
    };

    return { dark, toggle_theme };
}
