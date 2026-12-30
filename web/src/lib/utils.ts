import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';

const StyleUtils = {
    /**
     * 合并条件类名并解析 Tailwind 样式优先级冲突。
     * @param inputs 任意类名输入。
     * @returns 合并后的类名字符串。
     */
    cn(...inputs: ClassValue[]) {
        return twMerge(clsx(inputs));
    },
};

export default StyleUtils;
