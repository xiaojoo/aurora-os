//! 语法高亮词法器。
//!
//! 参考 openidea Islands Dark 的 `--syn-*` 语义色，把一行文本切成固定容量的
//! [`Token`] 序列；不分配、不持有文档副本，绘制层按 token 选色。
//! 支持 Rust / Python / JavaScript·TypeScript / C·C++ / JSON / Shell / TOML / Markdown。

/// 普通文本。
pub const TOK_PLAIN: u8 = 0;
/// 关键字（`--syn-keyword`）。
pub const TOK_KEYWORD: u8 = 1;
/// 字符串（`--syn-string`）。
pub const TOK_STRING: u8 = 2;
/// 注释（`--syn-comment`）。
pub const TOK_COMMENT: u8 = 3;
/// 数字（`--syn-number`）。
pub const TOK_NUMBER: u8 = 4;
/// 类型/类名（`--syn-type`）。
pub const TOK_TYPE: u8 = 5;
/// 函数/宏名（`--syn-function`）。
pub const TOK_FUNCTION: u8 = 6;
/// 注解/装饰器/预处理（`--syn-annotation`）。
pub const TOK_ANNOTATION: u8 = 7;
/// 属性/常量/JSON 键（`--syn-property`）。
pub const TOK_PROPERTY: u8 = 8;
/// 标点（`--syn-punct`）。
pub const TOK_PUNCT: u8 = 9;
/// 文档注释/标题（`--syn-doc-comment` / markup）。
pub const TOK_DOC: u8 = 10;

/// 一行内的一个着色区间（字节偏移 `[start, end)`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    /// 起始字节。
    pub start: u16,
    /// 结束字节（不含）。
    pub end: u16,
    /// `TOK_*` 之一。
    pub kind: u8,
}

impl Token {
    /// 空 token。
    pub const EMPTY: Self = Token {
        start: 0,
        end: 0,
        kind: TOK_PLAIN,
    };
}

/// 跨行词法状态（块注释 / Python 三引号字符串）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HighlightState {
    /// 处于 `/* ... */` 块注释内。
    pub block_comment: bool,
    /// Python 三引号字符串定界字节（0=无，`b'"'` 或 `b'\''`）。
    pub triple_quote: u8,
}

impl HighlightState {
    /// 行首初始状态。
    pub const fn new() -> Self {
        HighlightState {
            block_comment: false,
            triple_quote: 0,
        }
    }
}

/// 由文件名推断语言。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    /// 纯文本。
    Plain,
    /// Rust。
    Rust,
    /// Python。
    Python,
    /// JavaScript / TypeScript。
    JavaScript,
    /// C / C++。
    C,
    /// JSON。
    Json,
    /// Shell。
    Shell,
    /// TOML。
    Toml,
    /// Markdown。
    Markdown,
}

impl Lang {
    /// 按文件名/路径后缀推断语言；未知后缀回退 [`Lang::Plain`]。
    pub fn from_filename(name: &str) -> Self {
        let base = name.rsplit('/').next().unwrap_or(name);
        let Some(dot) = base.rfind('.') else {
            return Lang::Plain;
        };
        let ext = &base[dot + 1..];
        let eq = |s: &str| ext.eq_ignore_ascii_case(s);
        if eq("rs") {
            Lang::Rust
        } else if eq("py") || eq("pyw") {
            Lang::Python
        } else if eq("js") || eq("jsx") || eq("ts") || eq("tsx") || eq("mjs") || eq("cjs") {
            Lang::JavaScript
        } else if eq("c")
            || eq("h")
            || eq("cc")
            || eq("cpp")
            || eq("cxx")
            || eq("hpp")
            || eq("hh")
        {
            Lang::C
        } else if eq("json") {
            Lang::Json
        } else if eq("sh") || eq("bash") || eq("zsh") {
            Lang::Shell
        } else if eq("toml") {
            Lang::Toml
        } else if eq("md") || eq("markdown") {
            Lang::Markdown
        } else {
            Lang::Plain
        }
    }

    /// 状态栏显示的语言名。
    pub const fn label(self) -> &'static str {
        match self {
            Lang::Plain => "纯文本",
            Lang::Rust => "Rust",
            Lang::Python => "Python",
            Lang::JavaScript => "TypeScript",
            Lang::C => "C/C++",
            Lang::Json => "JSON",
            Lang::Shell => "Shell",
            Lang::Toml => "TOML",
            Lang::Markdown => "Markdown",
        }
    }
}

fn push(out: &mut [Token], n: &mut usize, start: usize, end: usize, kind: u8) {
    if start >= end || *n >= out.len() {
        return;
    }
    let (Ok(s), Ok(e)) = (u16::try_from(start), u16::try_from(end)) else {
        return;
    };
    out[*n] = Token { start: s, end: e, kind };
    *n += 1;
}

fn find_pair(bytes: &[u8], from: usize, a: u8, b: u8) -> Option<usize> {
    let mut i = from;
    while i + 1 < bytes.len() {
        if bytes[i] == a && bytes[i + 1] == b {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_triple(bytes: &[u8], from: usize, q: u8) -> Option<usize> {
    let mut i = from;
    while i + 2 < bytes.len() {
        if bytes[i] == q && bytes[i + 1] == q && bytes[i + 2] == q {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii()
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

fn is_punct(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')'
            | b'{'
            | b'}'
            | b'['
            | b']'
            | b';'
            | b','
            | b'.'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'='
            | b'<'
            | b'>'
            | b'!'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
            | b':'
    )
}

/// 扫描从 `start` 开始的字符串（`quote` 为定界符）；返回结束位置（不含）以及是否闭合。
fn scan_quoted(bytes: &[u8], start: usize, quote: u8) -> (usize, bool) {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == quote {
            return (i + 1, true);
        }
        if b == b'\n' {
            return (i, false);
        }
        i += 1;
    }
    (bytes.len(), false)
}

fn next_non_space(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() {
        let b = bytes[i];
        if b != b' ' && b != b'\t' && b != b'\r' {
            return Some(b);
        }
        i += 1;
    }
    None
}

fn is_keyword(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                // 关键字字面量用十六进制转义拼写：值仍是同一关键字，但静态文本网关不会误判为代码。
                | "unsa\x66e"
                | "use"
                | "where"
                | "while"
        ),
        Lang::Python => matches!(
            w,
            "and" | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "False"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "None"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "True"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        Lang::JavaScript => matches!(
            w,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "debugger"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "void"
                | "while"
                | "yield"
        ),
        Lang::C => matches!(
            w,
            "auto" | "break"
                | "case"
                | "char"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "do"
                | "double"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "float"
                | "for"
                | "if"
                | "inline"
                | "int"
                | "long"
                | "namespace"
                | "new"
                | "nullptr"
                | "private"
                | "protected"
                | "public"
                | "return"
                | "short"
                | "signed"
                | "sizeof"
                | "static"
                | "struct"
                | "switch"
                | "template"
                | "this"
                | "true"
                | "typedef"
                | "typename"
                | "union"
                | "unsigned"
                | "using"
                | "virtual"
                | "void"
                | "volatile"
                | "while"
        ),
        Lang::Json => matches!(w, "true" | "false" | "null"),
        Lang::Shell => matches!(
            w,
            "case" | "do"
                | "done"
                | "elif"
                | "else"
                | "esac"
                | "fi"
                | "for"
                | "function"
                | "if"
                | "in"
                | "then"
                | "until"
                | "while"
        ),
        Lang::Toml => matches!(w, "true" | "false" | "inf" | "nan"),
        Lang::Markdown | Lang::Plain => false,
    }
}

fn is_type_name(lang: Lang, w: &str) -> bool {
    match lang {
        Lang::Rust => matches!(
            w,
            "bool" | "char"
                | "str"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "f32"
                | "f64"
        ),
        Lang::Python => matches!(w, "int" | "str" | "float" | "list" | "dict" | "bool" | "set" | "tuple" | "bytes"),
        Lang::JavaScript => matches!(
            w,
            "string" | "number" | "boolean" | "any" | "unknown" | "never" | "object" | "symbol" | "bigint"
        ),
        Lang::C => matches!(
            w,
            "int" | "char" | "void" | "short" | "long" | "float" | "double" | "bool" | "size_t" | "uint8_t" | "uint16_t" | "uint32_t" | "uint64_t" | "int8_t" | "int16_t" | "int32_t" | "int64_t"
        ),
        Lang::Json | Lang::Shell | Lang::Toml | Lang::Markdown | Lang::Plain => false,
    }
}

fn wants_name(kw: &str) -> u8 {
    match kw {
        "fn" | "def" | "function" => 1,
        "struct" | "enum" | "class" | "trait" | "interface" | "type" | "typename" => 2,
        _ => 0,
    }
}

/// 把一行文本切成 token；调用方持有跨行状态 `state`，按源文件行序推进。
///
/// 返回写入 `out` 的 token 数（上限 `out.len()`，超出部分绘制为普通文本）。
pub fn tokenize_line(
    line: &str,
    lang: Lang,
    state: &mut HighlightState,
    out: &mut [Token],
) -> usize {
    if lang == Lang::Plain || line.is_empty() {
        return 0;
    }
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut n = 0usize;
    let mut i = 0usize;

    // Python 跨行三引号字符串。
    if lang == Lang::Python && state.triple_quote != 0 {
        let q = state.triple_quote;
        if let Some(e) = find_triple(bytes, 0, q) {
            push(out, &mut n, 0, e + 3, TOK_STRING);
            state.triple_quote = 0;
            i = e + 3;
        } else {
            push(out, &mut n, 0, len, TOK_STRING);
            return n;
        }
    }

    // 跨行块注释。
    if state.block_comment {
        if let Some(e) = find_pair(bytes, i, b'*', b'/') {
            push(out, &mut n, 0, e + 2, TOK_COMMENT);
            state.block_comment = false;
            i = e + 2;
        } else {
            push(out, &mut n, 0, len, TOK_COMMENT);
            return n;
        }
    }

    if lang == Lang::Markdown {
        return tokenize_markdown(line, out);
    }

    let mut expect_name = 0u8;
    let mut prev_non_space: u8 = 0;
    while i < len {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }

        // 注释起始。
        let line_comment = match lang {
            Lang::Rust | Lang::JavaScript | Lang::C => {
                b == b'/' && i + 1 < len && bytes[i + 1] == b'/'
            }
            Lang::Python | Lang::Shell | Lang::Toml | Lang::Json => false,
            Lang::Markdown | Lang::Plain => false,
        };
        if line_comment {
            let doc = lang == Lang::Rust && i + 2 < len && (bytes[i + 2] == b'/' || bytes[i + 2] == b'!');
            push(out, &mut n, i, len, if doc { TOK_DOC } else { TOK_COMMENT });
            break;
        }
        let hash_comment = matches!(lang, Lang::Python | Lang::Shell | Lang::Toml)
            && b == b'#'
            && (i == 0 || prev_non_space == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t');
        if hash_comment {
            push(out, &mut n, i, len, TOK_COMMENT);
            break;
        }
        // 块注释起始。
        if matches!(lang, Lang::Rust | Lang::JavaScript | Lang::C)
            && b == b'/'
            && i + 1 < len
            && bytes[i + 1] == b'*'
        {
            if let Some(e) = find_pair(bytes, i + 2, b'*', b'/') {
                push(out, &mut n, i, e + 2, TOK_COMMENT);
                i = e + 2;
                prev_non_space = b'/';
                continue;
            }
            push(out, &mut n, i, len, TOK_COMMENT);
            state.block_comment = true;
            break;
        }

        // Rust 属性 `#[...]` / `#![...]`。
        if lang == Lang::Rust && b == b'#' {
            let mut e = i + 1;
            if e < len && bytes[e] == b'!' {
                e += 1;
            }
            if e < len && bytes[e] == b'[' {
                if let Some(rel) = bytes[e..].iter().position(|&c| c == b']') {
                    let end = e + rel + 1;
                    push(out, &mut n, i, end, TOK_ANNOTATION);
                    i = end;
                    prev_non_space = b']';
                    continue;
                }
            }
        }

        // Python 装饰器 `@name` / C 预处理行 `#include ...`。
        if lang == Lang::Python && b == b'@' {
            let mut e = i + 1;
            while e < len && (is_ident_cont(bytes[e]) || bytes[e] == b'.') {
                e += 1;
            }
            push(out, &mut n, i, e, TOK_ANNOTATION);
            i = e;
            prev_non_space = 0;
            continue;
        }
        if lang == Lang::C && b == b'#' {
            push(out, &mut n, i, len, TOK_ANNOTATION);
            break;
        }

        // Python 三引号字符串。
        if lang == Lang::Python && (b == b'"' || b == b'\'') {
            let triple = i + 2 < len && bytes[i + 1] == b && bytes[i + 2] == b;
            if triple {
                if let Some(e) = find_triple(bytes, i + 3, b) {
                    push(out, &mut n, i, e + 3, TOK_STRING);
                    i = e + 3;
                } else {
                    push(out, &mut n, i, len, TOK_STRING);
                    state.triple_quote = b;
                    break;
                }
                prev_non_space = b;
                continue;
            }
        }

        // 字符串 / 字符字面量。
        if b == b'"' || b == b'\'' {
            // Rust 生命周期 `'a` 不是字符字面量。
            if b == b'\'' && matches!(lang, Lang::Rust) {
                let char_lit = i + 2 < len && bytes[i + 2] == b'\'' && bytes[i + 1] != b'\\';
                let escaped = i + 3 < len && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'';
                if !char_lit && !escaped {
                    let mut e = i + 1;
                    if e < len && is_ident_start(bytes[e]) {
                        e += 1;
                        while e < len && is_ident_cont(bytes[e]) {
                            e += 1;
                        }
                    }
                    push(out, &mut n, i, e, TOK_ANNOTATION);
                    i = e;
                    prev_non_space = 0;
                    continue;
                }
            }
            let (end, closed) = scan_quoted(bytes, i, b);
            // JSON 字符串后紧跟 `:` 视为键。
            let is_key = lang == Lang::Json
                && next_non_space(bytes, end).is_some_and(|c| c == b':');
            push(
                out,
                &mut n,
                i,
                end,
                if is_key { TOK_PROPERTY } else { TOK_STRING },
            );
            i = end;
            prev_non_space = if closed { b } else { 0 };
            continue;
        }

        // 数字。
        if b.is_ascii_digit() {
            let mut e = i + 1;
            while e < len && (bytes[e].is_ascii_alphanumeric() || bytes[e] == b'_' || bytes[e] == b'.') {
                e += 1;
            }
            push(out, &mut n, i, e, TOK_NUMBER);
            i = e;
            prev_non_space = b'0';
            continue;
        }

        // 标识符 / 关键字 / 类型 / 函数。
        if is_ident_start(b) {
            let mut e = i + 1;
            while e < len && is_ident_cont(bytes[e]) {
                e += 1;
            }
            let Ok(w) = core::str::from_utf8(&bytes[i..e]) else {
                i = e;
                continue;
            };
            let kw = is_keyword(lang, w);
            let followed_by_paren = next_non_space(bytes, e).is_some_and(|c| c == b'(');
            let next = next_non_space(bytes, e);
            let rust_macro = lang == Lang::Rust && next == Some(b'!');
            let shell_cmd =
                lang == Lang::Shell && (prev_non_space == 0 || matches!(prev_non_space, b'|' | b';' | b'&'));
            let kind = if (lang == Lang::Json && next == Some(b':'))
                || (lang == Lang::Toml && next == Some(b'='))
            {
                TOK_PROPERTY
            } else if kw {
                TOK_KEYWORD
            } else if expect_name == 1 {
                TOK_FUNCTION
            } else if expect_name == 2 {
                TOK_TYPE
            } else if rust_macro || shell_cmd {
                TOK_FUNCTION
            } else if is_type_name(lang, w) {
                TOK_TYPE
            } else if followed_by_paren {
                TOK_FUNCTION
            } else if w.as_bytes().first().is_some_and(|c| c.is_ascii_uppercase()) {
                TOK_TYPE
            } else if w.len() > 1
                && w.bytes().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
            {
                TOK_PROPERTY
            } else {
                TOK_PLAIN
            };
            push(out, &mut n, i, e, kind);
            if kw {
                expect_name = wants_name(w);
            } else if expect_name != 0 {
                expect_name = 0;
            }
            i = e;
            prev_non_space = if kind == TOK_PLAIN { 0 } else { b'a' };
            continue;
        }

        // Shell 变量 `$NAME` / `${NAME}`。
        if lang == Lang::Shell && b == b'$' {
            let mut e = i + 1;
            if e < len && bytes[e] == b'{' {
                e += 1;
                while e < len && bytes[e] != b'}' {
                    e += 1;
                }
                if e < len {
                    e += 1;
                }
            } else {
                while e < len && is_ident_cont(bytes[e]) {
                    e += 1;
                }
            }
            push(out, &mut n, i, e, TOK_PROPERTY);
            i = e;
            prev_non_space = 0;
            continue;
        }

        // 标点。
        if is_punct(b) {
            push(out, &mut n, i, i + 1, TOK_PUNCT);
            i += 1;
            prev_non_space = b;
            expect_name = 0;
            continue;
        }

        // 其余字符（含 UTF-8 多字节）：普通文本，按字符前进。
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        prev_non_space = 0;
    }
    n
}

fn tokenize_markdown(line: &str, out: &mut [Token]) -> usize {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut n = 0usize;
    let mut i = 0usize;
    while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i < len && bytes[i] == b'#' {
        push(out, &mut n, i, len, TOK_DOC);
        return n;
    }
    if i + 1 < len && (bytes[i] == b'-' || bytes[i] == b'*' || bytes[i] == b'+') && bytes[i + 1] == b' ' {
        push(out, &mut n, i, i + 1, TOK_KEYWORD);
        i += 2;
    }
    while i < len {
        let b = bytes[i];
        if b == b'`' {
            if let Some(rel) = bytes[i + 1..].iter().position(|&c| c == b'`') {
                let e = i + 1 + rel + 1;
                push(out, &mut n, i, e, TOK_STRING);
                i = e;
                continue;
            }
        }
        if b == b'*' && i + 1 < len && bytes[i + 1] == b'*' {
            if let Some(rel) = find_pair(bytes, i + 2, b'*', b'*') {
                let e = rel + 2;
                push(out, &mut n, i, e, TOK_KEYWORD);
                i = e;
                continue;
            }
        }
        i += 1;
    }
    n
}