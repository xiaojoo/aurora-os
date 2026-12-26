//! 设置页真实文本输入状态。
//!
//! 全部用定长缓冲区，零堆分配、`Copy`，可以直接挂在 `SettingsUi` 上随桌面状态复制。
//! 每个输入框用稳定的 `INPUT_*` 编号标识，同一时刻只有一个输入框持有焦点；
//! 字符输入、退格与 Esc 由 `SettingsInputs::key` 统一处理。

/// 单个输入框容量（字节，UTF-8）。
pub const INPUT_CAP: usize = 48;

/// 没有输入框聚焦。
pub const INPUT_NONE: u8 = 0;
/// 侧栏「搜索设置…」。
pub const INPUT_SIDEBAR: u8 = 1;
/// 已安装应用子页搜索框。
pub const INPUT_APPLIST: u8 = 2;
/// 环境变量子页搜索框。
pub const INPUT_ENV_QUERY: u8 = 3;
/// 环境变量表单「名称」。
pub const INPUT_ENV_NAME: u8 = 4;
/// 环境变量表单「值」。
pub const INPUT_ENV_VALUE: u8 = 5;
/// VPN 表单「名称」。
pub const INPUT_VPN_NAME: u8 = 6;
/// VPN 表单「服务器地址」。
pub const INPUT_VPN_SERVER: u8 = 7;
/// 防火墙子页「搜索规则」。
pub const INPUT_FW_QUERY: u8 = 8;
/// 防火墙表单「规则名称」。
pub const INPUT_FW_NAME: u8 = 9;
/// 防火墙表单「TCP 端口」。
pub const INPUT_FW_PORT: u8 = 10;
/// 用户与凭据子页「添加用户 / 用户名」。
pub const INPUT_USER_NAME: u8 = 11;

/// 定长可编辑文本缓冲区。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextField {
    buf: [u8; INPUT_CAP],
    len: u8,
}

impl TextField {
    pub const EMPTY: Self = Self {
        buf: [0u8; INPUT_CAP],
        len: 0,
    };

    pub const fn empty() -> Self {
        Self::EMPTY
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.buf[0] = 0;
    }

    /// 整段替换为指定文本；超过容量时按 UTF-8 字符边界截断。
    pub fn set_str(&mut self, s: &str) {
        let mut n = 0usize;
        for ch in s.chars() {
            let mut b = [0u8; 4];
            let enc = ch.encode_utf8(&mut b).as_bytes();
            if n + enc.len() > INPUT_CAP {
                break;
            }
            self.buf[n..n + enc.len()].copy_from_slice(enc);
            n += enc.len();
        }
        self.len = n as u8;
        if n < INPUT_CAP {
            self.buf[n] = 0;
        }
    }

    /// 追加一个可打印 ASCII 字节（与桌面现有按键输入同口径）。
    pub fn push(&mut self, b: u8) -> bool {
        if !(0x20..=0x7E).contains(&b) {
            return false;
        }
        if (self.len as usize) >= INPUT_CAP {
            return false;
        }
        self.buf[self.len as usize] = b;
        self.len += 1;
        true
    }

    /// 删除最后一个 UTF-8 字符（ASCII 退格与中文编辑共用）。
    pub fn backspace(&mut self) {
        if self.len == 0 {
            return;
        }
        let mut n = self.len as usize - 1;
        while n > 0 && (self.buf[n] & 0xC0) == 0x80 {
            n -= 1;
        }
        self.len = n as u8;
        self.buf[n] = 0;
    }
}

/// 设置页全部输入框与配套选择状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsInputs {
    /// 当前聚焦的输入框编号，`INPUT_NONE` = 无。
    pub active: u8,
    pub sidebar: TextField,
    pub applist_query: TextField,
    pub env_query: TextField,
    pub env_name: TextField,
    pub env_value: TextField,
    pub vpn_name: TextField,
    pub vpn_server: TextField,
    pub firewall_query: TextField,
    pub firewall_name: TextField,
    pub firewall_port: TextField,
    pub users_name: TextField,
    /// 环境变量表单：作用域 0 用户 / 1 系统 / 2 会话。
    pub env_scope_mode: u8,
    /// 环境变量表单：可见范围 0 所有应用 / 1 已授权 / 2 仅自身。
    pub env_visibility: u8,
    /// 添加用户角色：0 管理员 / 1 标准账户。
    pub users_role: u8,
}

impl SettingsInputs {
    pub const fn new() -> Self {
        Self {
            active: INPUT_NONE,
            sidebar: TextField::EMPTY,
            applist_query: TextField::EMPTY,
            env_query: TextField::EMPTY,
            env_name: TextField::EMPTY,
            env_value: TextField::EMPTY,
            vpn_name: TextField::EMPTY,
            vpn_server: TextField::EMPTY,
            firewall_query: TextField::EMPTY,
            firewall_name: TextField::EMPTY,
            firewall_port: TextField::EMPTY,
            users_name: TextField::EMPTY,
            env_scope_mode: 0,
            env_visibility: 0,
            users_role: 0,
        }
    }

    pub fn field(&self, id: u8) -> Option<&TextField> {
        match id {
            INPUT_SIDEBAR => Some(&self.sidebar),
            INPUT_APPLIST => Some(&self.applist_query),
            INPUT_ENV_QUERY => Some(&self.env_query),
            INPUT_ENV_NAME => Some(&self.env_name),
            INPUT_ENV_VALUE => Some(&self.env_value),
            INPUT_VPN_NAME => Some(&self.vpn_name),
            INPUT_VPN_SERVER => Some(&self.vpn_server),
            INPUT_FW_QUERY => Some(&self.firewall_query),
            INPUT_FW_NAME => Some(&self.firewall_name),
            INPUT_FW_PORT => Some(&self.firewall_port),
            INPUT_USER_NAME => Some(&self.users_name),
            _ => None,
        }
    }

    pub fn field_mut(&mut self, id: u8) -> Option<&mut TextField> {
        match id {
            INPUT_SIDEBAR => Some(&mut self.sidebar),
            INPUT_APPLIST => Some(&mut self.applist_query),
            INPUT_ENV_QUERY => Some(&mut self.env_query),
            INPUT_ENV_NAME => Some(&mut self.env_name),
            INPUT_ENV_VALUE => Some(&mut self.env_value),
            INPUT_VPN_NAME => Some(&mut self.vpn_name),
            INPUT_VPN_SERVER => Some(&mut self.vpn_server),
            INPUT_FW_QUERY => Some(&mut self.firewall_query),
            INPUT_FW_NAME => Some(&mut self.firewall_name),
            INPUT_FW_PORT => Some(&mut self.firewall_port),
            INPUT_USER_NAME => Some(&mut self.users_name),
            _ => None,
        }
    }

    pub fn str_of(&self, id: u8) -> &str {
        self.field(id).map(TextField::as_str).unwrap_or("")
    }

    pub fn focus(&mut self, id: u8) {
        self.active = if self.field(id).is_some() { id } else { INPUT_NONE };
    }

    pub fn blur(&mut self) {
        self.active = INPUT_NONE;
    }

    pub fn is_focus(&self, id: u8) -> bool {
        self.active == id
    }

    /// 处理聚焦输入框的一次按键；返回是否消费该按键。
    pub fn key(&mut self, c: u8) -> bool {
        if self.active == INPUT_NONE {
            return false;
        }
        match c {
            0x1B => {
                if self.active == INPUT_SIDEBAR {
                    if let Some(f) = self.field_mut(INPUT_SIDEBAR) {
                        if !f.is_empty() {
                            f.clear();
                        }
                    }
                }
                self.active = INPUT_NONE;
                true
            }
            0x08 | 0x7F => {
                if let Some(f) = self.field_mut(self.active) {
                    f.backspace();
                }
                true
            }
            b'\r' | b'\n' => {
                // 侧栏搜索保持焦点方便继续改词；表单与页内搜索回车即提交/失焦。
                if self.active != INPUT_SIDEBAR {
                    self.active = INPUT_NONE;
                }
                true
            }
            0x20..=0x7E => {
                if let Some(f) = self.field_mut(self.active) {
                    let _ = f.push(c);
                }
                true
            }
            _ => false,
        }
    }
}

impl Default for SettingsInputs {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_field_edits_and_backspaces_utf8() {
        let mut f = TextField::EMPTY;
        for b in b"abc" {
            assert!(f.push(*b));
        }
        assert_eq!(f.as_str(), "abc");
        f.backspace();
        assert_eq!(f.as_str(), "ab");
        f.set_str("环境变量");
        assert_eq!(f.as_str(), "环境变量");
        f.backspace();
        assert_eq!(f.as_str(), "环境变");
        f.clear();
        assert!(f.is_empty());
    }

    #[test]
    fn only_one_input_has_focus_and_escape_blurs() {
        let mut i = SettingsInputs::new();
        i.focus(INPUT_ENV_QUERY);
        for b in b"java" {
            assert!(i.key(*b));
        }
        assert_eq!(i.str_of(INPUT_ENV_QUERY), "java");
        assert!(i.key(0x08));
        assert_eq!(i.str_of(INPUT_ENV_QUERY), "jav");
        assert_eq!(i.active, INPUT_ENV_QUERY);
        i.focus(INPUT_ENV_NAME);
        assert_eq!(i.active, INPUT_ENV_NAME);
        assert!(i.key(0x1B));
        assert_eq!(i.active, INPUT_NONE);
        assert!(!i.key(b'a'));
    }
}