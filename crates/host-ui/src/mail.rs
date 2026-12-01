//! 邮件状态机:四个文件夹、已读/未读、归档/删除/恢复/永久删除、撰写与发送。
//! 纯逻辑(无 UI 依赖),本地模拟数据,可单元测试。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    Inbox,
    Sent,
    Archive,
    Trash,
}

impl Folder {
    pub fn from_code(code: i32) -> Folder {
        match code {
            1 => Folder::Sent,
            2 => Folder::Archive,
            3 => Folder::Trash,
            _ => Folder::Inbox,
        }
    }

    pub fn code(self) -> i32 {
        match self {
            Folder::Inbox => 0,
            Folder::Sent => 1,
            Folder::Archive => 2,
            Folder::Trash => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Folder::Inbox => "收件箱",
            Folder::Sent => "已发送",
            Folder::Archive => "已归档",
            Folder::Trash => "已删除",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    pub id: i32,
    pub folder: Folder,
    pub who: String,
    pub subject: String,
    pub body: String,
    pub time: String,
    pub unread: bool,
}

impl Mail {
    /// 头像上的首字。
    pub fn initial(&self) -> String {
        self.who.chars().next().map(String::from).unwrap_or_else(|| "?".to_string())
    }
}

#[derive(Clone, Debug)]
pub struct Mailbox {
    mails: Vec<Mail>,
    folder: Folder,
    selected: Option<i32>,
    next_id: i32,
    notice: String,
}

impl Default for Mailbox {
    fn default() -> Self {
        Self::new()
    }
}

fn mail(id: i32, folder: Folder, who: &str, subject: &str, body: &str, time: &str, unread: bool) -> Mail {
    Mail {
        id,
        folder,
        who: who.to_string(),
        subject: subject.to_string(),
        body: body.to_string(),
        time: time.to_string(),
        unread,
    }
}

impl Mailbox {
    pub fn new() -> Self {
        let mails = vec![
            mail(1, Folder::Inbox, "周工作组", "设计评审会议纪要", "本周的设计评审已安排在会议室 3,时间为 10:00。请提前准备好 Aurora Shell 的最新界面截图,我们会逐项对照设计稿检查。", "09:12", true),
            mail(2, Folder::Inbox, "系统", "AuroraFS 磁盘空间不足提醒", "系统检测到磁盘使用率已达到 80%,建议清理缓存或扩容数据分区。", "昨天", true),
            mail(3, Folder::Inbox, "内核组", "内核周会议程", "本周内核周会将讨论:每 CPU 运行队列、AP 迁移、定时器源收尾。", "昨天", false),
            mail(4, Folder::Inbox, "构建机器人", "CI 构建通知:host-ui 编译通过", "分支 main 的最新提交已通过 CI,共 17/17 项检查通过。", "11-27", false),
            mail(5, Folder::Sent, "我", "Re: 发布计划", "收到,周三前给出最终清单。", "11-26", false),
            mail(6, Folder::Archive, "安全组", "季度安全巡检报告", "本季度巡检无高危项,详见附件。", "11-10", false),
        ];
        let mut mailbox = Self {
            mails,
            folder: Folder::Inbox,
            selected: None,
            next_id: 100,
            notice: String::new(),
        };
        mailbox.open_folder(Folder::Inbox);
        mailbox
    }

    pub fn folder(&self) -> Folder {
        self.folder
    }

    pub fn notice(&self) -> &str {
        &self.notice
    }

    pub fn selected_id(&self) -> Option<i32> {
        self.selected
    }

    pub fn selected_mail(&self) -> Option<&Mail> {
        let id = self.selected?;
        self.mails.iter().find(|m| m.id == id && m.folder == self.folder)
    }

    /// 当前文件夹内的邮件,按插入顺序(新发送的排在最后)。
    pub fn list(&self) -> Vec<&Mail> {
        self.mails.iter().filter(|m| m.folder == self.folder).collect()
    }

    pub fn count_in(&self, folder: Folder) -> usize {
        self.mails.iter().filter(|m| m.folder == folder).count()
    }

    pub fn unread_count(&self) -> usize {
        self.mails.iter().filter(|m| m.folder == Folder::Inbox && m.unread).count()
    }

    pub fn open_folder(&mut self, folder: Folder) {
        self.folder = folder;
        self.notice.clear();
        self.selected = self.mails.iter().find(|m| m.folder == folder).map(|m| m.id);
        self.mark_selected_read();
    }

    pub fn select(&mut self, id: i32) {
        if self.mails.iter().any(|m| m.id == id && m.folder == self.folder) {
            self.selected = Some(id);
            self.notice.clear();
            self.mark_selected_read();
        }
    }

    fn mark_selected_read(&mut self) {
        if let Some(id) = self.selected {
            if let Some(m) = self.mails.iter_mut().find(|m| m.id == id) {
                m.unread = false;
            }
        }
    }

    pub fn toggle_unread(&mut self) {
        if let Some(id) = self.selected {
            if let Some(m) = self.mails.iter_mut().find(|m| m.id == id) {
                m.unread = !m.unread;
            }
        }
    }

    /// 把选中的邮件移到目标文件夹,然后回到当前文件夹并选中下一封。
    fn move_selected(&mut self, to: Folder, notice: &str) {
        let Some(id) = self.selected else {
            return;
        };
        if let Some(m) = self.mails.iter_mut().find(|m| m.id == id) {
            m.folder = to;
        }
        let current = self.folder;
        self.open_folder(current);
        self.notice = notice.to_string();
    }

    pub fn archive_selected(&mut self) {
        if self.folder == Folder::Inbox {
            self.move_selected(Folder::Archive, "已归档");
        }
    }

    /// 删除:非"已删除"文件夹里移入已删除;已删除里再删则永久移除。
    pub fn delete_selected(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        if self.folder == Folder::Trash {
            self.mails.retain(|m| m.id != id);
            let current = self.folder;
            self.open_folder(current);
            self.notice = "已永久删除".to_string();
        } else {
            self.move_selected(Folder::Trash, "已移到已删除");
        }
    }

    pub fn restore_selected(&mut self) {
        if self.folder == Folder::Trash {
            self.move_selected(Folder::Inbox, "已恢复到收件箱");
        }
    }

    /// 发送:收件人不能为空。成功后进入"已发送"并选中新邮件。
    pub fn send(&mut self, to: &str, subject: &str, body: &str) -> Result<(), &'static str> {
        let to = to.trim();
        if to.is_empty() {
            return Err("请填写收件人");
        }
        let id = self.next_id;
        self.next_id += 1;
        let subject = if subject.trim().is_empty() { "(无主题)" } else { subject.trim() };
        self.mails.push(mail(id, Folder::Sent, to, subject, body, "刚刚", false));
        self.folder = Folder::Sent;
        self.selected = Some(id);
        self.notice = "已发送".to_string();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Folder, Mailbox};

    #[test]
    fn opening_inbox_selects_first_and_marks_it_read() {
        let mb = Mailbox::new();
        assert_eq!(mb.folder(), Folder::Inbox);
        assert_eq!(mb.selected_id(), Some(1));
        assert_eq!(mb.unread_count(), 1); // 第 1 封已读,只剩第 2 封未读
    }

    #[test]
    fn selecting_marks_read_and_toggle_restores_unread() {
        let mut mb = Mailbox::new();
        mb.select(2);
        assert_eq!(mb.unread_count(), 0);
        mb.toggle_unread();
        assert_eq!(mb.unread_count(), 1);
    }

    #[test]
    fn select_ignores_mail_from_other_folder() {
        let mut mb = Mailbox::new();
        mb.select(5); // 5 在已发送
        assert_eq!(mb.selected_id(), Some(1));
    }

    #[test]
    fn archive_moves_and_selects_next() {
        let mut mb = Mailbox::new();
        mb.archive_selected();
        assert_eq!(mb.count_in(Folder::Archive), 2);
        assert_eq!(mb.count_in(Folder::Inbox), 3);
        assert_eq!(mb.selected_id(), Some(2));
        assert_eq!(mb.notice(), "已归档");
    }

    #[test]
    fn delete_then_restore_round_trip() {
        let mut mb = Mailbox::new();
        mb.delete_selected();
        assert_eq!(mb.count_in(Folder::Trash), 1);
        mb.open_folder(Folder::Trash);
        assert_eq!(mb.selected_id(), Some(1));
        mb.restore_selected();
        assert_eq!(mb.count_in(Folder::Trash), 0);
        assert_eq!(mb.count_in(Folder::Inbox), 4);
    }

    #[test]
    fn deleting_from_trash_is_permanent() {
        let mut mb = Mailbox::new();
        mb.delete_selected();
        mb.open_folder(Folder::Trash);
        mb.delete_selected();
        assert_eq!(mb.count_in(Folder::Trash), 0);
        assert_eq!(mb.notice(), "已永久删除");
        assert_eq!(mb.selected_id(), None);
    }

    #[test]
    fn send_requires_recipient_and_lands_in_sent() {
        let mut mb = Mailbox::new();
        assert_eq!(mb.send("  ", "x", "y"), Err("请填写收件人"));
        assert!(mb.send("alice", "", "hello").is_ok());
        assert_eq!(mb.folder(), Folder::Sent);
        assert_eq!(mb.count_in(Folder::Sent), 2);
        let sent = mb.selected_mail().expect("sent mail selected");
        assert_eq!(sent.subject, "(无主题)");
        assert_eq!(sent.who, "alice");
    }

    #[test]
    fn repeated_sends_never_lose_mail() {
        let mut mb = Mailbox::new();
        for n in 0..30 {
            assert!(mb.send("bob", &format!("s{n}"), "").is_ok());
        }
        assert_eq!(mb.count_in(Folder::Sent), 31);
    }

    #[test]
    fn initial_uses_first_char_or_question_mark() {
        let mb = Mailbox::new();
        assert_eq!(mb.selected_mail().map(|m| m.initial()), Some("周".to_string()));
        let mut mb = Mailbox::new();
        let _ = mb.send("?", "s", "b");
        assert_eq!(mb.selected_mail().map(|m| m.initial()), Some("?".to_string()));
    }
}
