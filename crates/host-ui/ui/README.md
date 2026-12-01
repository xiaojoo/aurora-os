# Aurora Desktop UI 架构

```
ui/
├── main.slint              入口:只组合模块 + 对外接口(与 src/main.rs 约定不变)
├── theme/theme.slint       Theme 全局令牌(颜色/字体/度量),对应设计稿 --page-* 变量
├── components/             通用原子控件,无业务状态
│   ├── label / window-frame / window-dot / drag-area / glass-panel
│   ├── dock-button / tray-button / icon-tile / sidebar-row / file-row
│   └── settings-tile / control-tile / accent-slider / progress-bar / search-box / card / avatar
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
- Rust 接口保持:`terminal-output / current-time / current-date / widget-date / terminal-input / run-command / quit`。
