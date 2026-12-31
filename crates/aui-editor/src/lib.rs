//! # aui-editor — Aurora OS 文本编辑器内核（openidea 编辑器基本功能抽取）
//!
//! 从 [l0ng-ai/openidea](https://github.com/l0ng-ai/openidea) 的编辑器内核抽取的
//! 基本能力，放在独立文件夹 `crates/aui-editor/` 中；`no_std`、零堆、零依赖、零 `unsafe`。
//!
//! 已抽取：
//! - [`doc`]：固定容量 UTF-8 文档模型、逻辑行、行列换算；
//! - [`selection`]：锚点选区；
//! - [`history`]：固定容量逆操作撤销/重做（连续输入合并、分组）；
//! - [`save`]：校验宿主的保存请求和回执；
//! - [`clipboard`]：进程内固定容量剪贴板；
//! - [`find`]：查找/替换状态与匹配计数（含 Match Case / Whole Word 选项）；
//! - [`highlight`]：多语言语法高亮词法器（固定容量 token，不分配）；
//! - [`editor::Editor`]：光标移动、编辑命令、查找替换与 IDEA 风格键位分派。
//!
//! 不包含：Git/VCS、LSP、插件、多文档标签页、文件读写（由宿主桌面决定）。
//!
//! ## 独立使用
//!
//! ```rust
//! use aui_editor::Editor;
//!
//! let mut ed = Editor::from_text("hello");
//! ed.handle_byte(b'!');          // 文末插入 '!'
//! assert_eq!(ed.text(), "hello!");
//! ed.handle_byte(0x1A);          // Ctrl+Z
//! assert_eq!(ed.text(), "hello");
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod clipboard;
pub mod doc;
pub mod editor;
pub mod find;
mod grapheme;
mod grapheme_data;
pub mod highlight;
pub mod history;
pub mod paged;
pub mod save;
pub mod selection;

pub use clipboard::{Clip, CLIP_CAP};
pub use doc::{Document, BUF_CAP};
pub use editor::{
    Editor, INDENT, TAB_STOP, UI_CTRL, UI_DELETE, UI_DOWN, UI_END, UI_HOME, UI_LEFT, UI_PAGE_DOWN,
    UI_PAGE_UP, UI_RIGHT, UI_SHIFT, UI_UP,
};
pub use find::{FindOptions, FindState, FIND_CAP};
pub use grapheme::graphemes;
pub use highlight::{HighlightState, Lang, Token};
pub use history::{HIST_ARENA, UNDO_CAP};
pub use paged::{PageRequest, PagedState, MAX_OPEN_BYTES};
pub use save::{SaveStatus, SaveTicket};
pub use selection::Selection;

#[cfg(test)]
mod tests;
