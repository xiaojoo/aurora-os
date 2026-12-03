# Aurora Desktop UI 架构

```
ui/
├── main.slint              入口:只组合模块 + 对外接口(与 src/main.rs 约定不变)
├── theme/theme.slint       Theme 全局令牌(颜色/字体/度量),对应设计稿 --page-* 变量
├── components/             通用原子控件,无业务状态
│   ├── label / window-frame / window-dot / drag-area / glass-panel
│   ├── dock-button / tray-button / icon-tile / sidebar-row / file-row
│   ├── settings-tile / control-tile / accent-slider / progress-bar / search-box / card / avatar
│   └── row-icon / page-header  设置页的行内图标块与页面头(2026-12-02 按截图新增)
├── shell/                  桌面壳(无窗口内容)
│   └── desktop-icons / widgets / dock / task-bar / control-center
│       notification-center(+card) / launcher / power-menu
└── apps/                   应用窗口,均继承 WindowFrame
    ├── terminal-app / files-app
    └── settings-app + settings/{nav, page-overview, page-display, page-system, page-placeholder}
```

## 约定
- 颜色/字体/尺寸一律走 `Theme.*`,禁止在业务组件内写死色值(玻璃叠层半透明色除外)。
- 窗口位置、最大化、最小化状态由 `MainWindow` 持有,应用通过 `win-x <=> ...` 双向绑定。
- 新增应用:继承 `WindowFrame` → 在 `main.slint` 增加状态 + 一个 `if` 块 + z 值。
- 新增设置页:在 `apps/settings/` 新建 `page-*.slint`,在 `settings-nav` 与 `settings-app` 各加一行。
- 设置页**不画线**:卡片无描边、行间无分隔线、侧栏无竖分割线、标题栏无底部横线;
  分层只靠 `Theme.bg2`(窗口底)/ `Theme.card`(卡片)/ `Theme.tile`(行内图标块)三档底色。
- 设置窗口固定 1018×790(侧栏 268px + 内容区 46px 左内边距);分组卡片一律用 `Section`,
  带图标的行用 `OptionRow { icon-source: ...; has-icon: true; }`,图标色走 `icon-tint`。
- Rust 接口保持:`terminal-output / current-time / current-date / widget-date / terminal-input / run-command / quit`。
