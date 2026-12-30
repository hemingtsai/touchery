-- Touchery 示例主题
-- 安装：复制到 ~/Library/Application Support/touchery/themes/<名字>.lua
-- 规则：
--   * 文件必须 return 一个 table，包含 light / dark 两个子表（可只定义其一）
--   * 颜色格式：#rgb、#rrggbb 或 #rrggbbaa（最后两位是透明度）
--   * 未定义的颜色自动回退到内置 Industrial Desktop 对应亮/暗色的值
--   * 系统切换深浅色外观时自动套用对应的子表
--   * 旧版 card_bg / accent_* 等键仍兼容，新主题建议使用下面的语义键

return {
    name = "示例：暖色纸感",

    light = {
        bg            = "#f4efe6",
        surface       = "#faf6ef",
        surface_muted = "#efe8dc",
        hover         = "#e8dfd1",
        selected      = "#e0d5c4",
        line          = "#2b2620",
        line_muted    = "#d8cfc0",
        text          = "#2b2620",
        text_2        = "#5a5044",
        muted         = "#7a7163",
        link          = "#8a5a26",
        primary       = "#2b2620",
        primary_hover = "#3d352c",
        on_primary    = "#faf6ef",
        ok            = "#3e8e41",
        warn          = "#9a6a00",
        danger        = "#c2452d",
    },

    dark = {
        bg            = "#201b16",
        surface       = "#241f1a",
        surface_muted = "#2b251f",
        hover         = "#332c25",
        selected      = "#3c342b",
        line          = "#8b7d6b",
        line_muted    = "#463d33",
        text          = "#ede5d8",
        text_2        = "#b9ad9c",
        muted         = "#938777",
        link          = "#d8b48a",
        primary       = "#ede5d8",
        primary_hover = "#ffffff",
        on_primary    = "#201b16",
        ok            = "#7cc08a",
        warn          = "#d7aa5b",
        danger        = "#e07a66",
    },
}
