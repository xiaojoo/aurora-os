# aui-editor — 从 openidea 编辑器抽取的基本功能（独立文件夹）

本 crate 是参考 [l0ng-ai/openidea](https://github.com/l0ng-ai/openidea) 的编辑器内核
（`src/editor/core` 的文档模型、`cm/editing.ts` 的编辑命令、`cm/caretCommands.ts` 的
光标命令、`cm/find.ts` 的查找替换、`cm/smartKeys.ts` 的智能回车、`view/StatusItems.tsx`
的状态信息）抽取出来的**纯逻辑、零堆、`no_std`** 编辑器内核，放在独立目录
`crates/aui-editor/` 中，供 Aurora OS 的 AUI 文本编辑器使用。

## 已抽取的基本功能

- **文档模型**：固定容量 UTF-8 字节缓冲（`BUF_CAP=8192`），逻辑行、行列互转、
  UTF-8 字符边界安全的插入/删除/替换。
- **光标与选区**：`anchor/head` 锚点选区；左/右/上/下、按词（Ctrl+左右）、
  Home（智能行首）/End、文档首尾（Ctrl+Home/End）、PageUp/PageDown；
  Shift+方向键扩展选区，垂直移动保留目标列（goal column）；
  鼠标双击选词、三击选行。
- **编辑命令（IDEA 风格键位）**：插入、自动缩进回车（复制当前行前导空白）、
  Backspace/Delete、Tab 插入到下一制表位/多行缩进、Shift+Tab 反缩进、
  Ctrl+A 全选、Ctrl+C/X/V 复制剪切粘贴、Ctrl+Z 撤销、Ctrl+Y 重做
  （连续输入合并为一步，替换全部合并为一组）、Ctrl+D 复制行、
  Ctrl+↑/↓ 上移/下移整行（同时提供 `delete_line`/`move_line_up`/`move_line_down` API）。
- **查找替换**：Ctrl+F 查找、Ctrl+H 替换；输入即查、Enter 下一个、Tab 切换字段、
  替换当前/全部替换、匹配计数、自动循环回绕。
- **状态**：行/列、选区字符数、字符/字节数、已修改标记（与保存点比较的修订号）、
  撤销/重做可用性、缓冲区上限提示。

## 编辑失败与保存点

复制与剪切按 UTF-8 字节计量，最多 512 字节。选区超限时保留原剪贴板和选区。
编辑命令在写入前检查文档容量和撤销空间。每次命令最多占 96 条历史记录，
删除和插入的文本合计最多 2,048 字节。全部替换按原文匹配，多行反缩进只统计
实际改动的行。空间不足时整次拒绝，原文、选区、保存点和重做分支保持不变。
新命令可放下时，按完整撤销组淘汰最早记录。
单项替换会按当前查找选项复核选区。撤销使原匹配失效时，只重新查找，不改动正文。

`copy()`、`cut()`、`paste()` 等方法返回本次操作是否成功。
`handle_byte()` 和 `handle_ui_key()` 返回按键是否已处理，容量不足且需要显示
`notice` 时也返回 `true`。宿主应据此刷新提示，用 `is_dirty()` 判断是否有未保存修改。

草稿上的 Ctrl+S 只提示“草稿暂不能保存”。宿主确认当前版本已完整写入后才可调用
`mark_saved()`。撤销再重做可回到原保存点，撤销后另做编辑会分配新修订号。

## 明确不包含（“git 之类的先不要”）

- Git/VCS、补丁、差异、提交历史；
- LSP / 语义高亮 / 代码补全 / 重构；
- 插件系统、多文档标签页、终端、调试器、数据库、HTTP 客户端；
- 真实文件读写（由宿主桌面决定保存语义）。

这些属于 openidea 的 IDE 能力，不属于本轮“文本编辑器基本功能”。

## 用法

```rust
use aui_editor::Editor;

let mut ed = Editor::new();
ed.handle_byte(b'a');            // 键入
ed.handle_byte(0x1A);            // Ctrl+Z 撤销
ed.handle_ui_key(0x82);          // ← 方向键（内核 kbd UI 槽编码）
ed.handle_byte(0x06);            // Ctrl+F 查找
```

内核键盘驱动的 UI 键槽编码（与 `kernel/src/input/kbd.rs` 对齐）：
`0x80 + code`，`code`: 0 上 / 1 下 / 2 左 / 3 右 / 4 Home / 5 End /
6 PageUp / 7 PageDown / 8 Delete；修饰位：`0x10` = Shift，`0x20` = Ctrl。
