//! 设置全局搜索：一级（12 个侧栏主页）、二级（9 个子页）与三级（各页设置项）
//! 全部进入同一张静态索引；支持中文按 UTF-8 字节包含匹配，也支持英文/拼音关键词，
//! 这样在 QEMU 只有 ASCII 键盘输入时依然能搜到每个中文功能。

use crate::apps::settings::{settings_sub_parent, SettingsSub, SETTINGS_NAV};
use crate::settings_input::INPUT_SIDEBAR;
use crate::*;

/// 搜索浮层最多显示的结果数。
pub const SEARCH_MAX_RESULTS: usize = 8;

/// 索引条目：标题 + 关键词（空格分隔） + 所属一级 tab / 二级 sub / 层级。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchEntry {
    pub label: &'static str,
    pub keys: &'static str,
    pub tab: u8,
    pub sub: u8,
    /// 1 一级 / 2 二级 / 3 三级功能。
    pub level: u8,
}

impl SearchEntry {
    const fn new(label: &'static str, keys: &'static str, tab: u8, sub: u8, level: u8) -> Self {
        Self { label, keys, tab, sub, level }
    }
}

/// 全量设置功能索引。
///
/// 一级 = 侧栏 12 项；二级 = 9 个子页；三级 = 主页面与子页内的具体设置项/表单项/按钮。
pub const SETTINGS_SEARCH_INDEX: &[SearchEntry] = &[
    // ---------------- 一级：12 项侧栏主页 ----------------
    SearchEntry::new("系统状态", "overview status zonglan xitong zhuangtai home", 0, 0, 1),
    SearchEntry::new("显示与外观", "display appearance wallpaper theme accent xianshi waiguan bizhi zhuti", 1, 0, 1),
    SearchEntry::new("声音", "sound audio volume yinliang shengyin", 2, 0, 1),
    SearchEntry::new("输入与设备", "input devices keyboard mouse shuru shebei", 3, 0, 1),
    SearchEntry::new("网络与防火墙", "network firewall wifi vpn wangluo fanghuoqiang", 4, 0, 1),
    SearchEntry::new("电源", "power battery sleep dianyuan dianchi", 5, 0, 1),
    SearchEntry::new("存储与备份", "storage backup snapshot cunchu beifen", 6, 0, 1),
    SearchEntry::new("应用与默认项", "apps defaults installed yingyong moren", 7, 0, 1),
    SearchEntry::new("账户与安全", "account security password zhanghu yonghu anquan", 8, 0, 1),
    SearchEntry::new("时间与区域", "time region timezone language shijian quyu", 9, 0, 1),
    SearchEntry::new("辅助功能", "accessibility a11y fuzhu", 10, 0, 1),
    SearchEntry::new("系统与诊断", "system diagnostics update trouble xitong zhenduan", 11, 0, 1),

    // ---------------- 二级：9 个子页 ----------------
    SearchEntry::new("Wi-Fi", "wifi wlan wireless wuxian wangluo", 4, 1, 2),
    SearchEntry::new("VPN", "vpn", 4, 2, 2),
    SearchEntry::new("防火墙规则", "firewall rules fanghuoqiang guize", 4, 3, 2),
    SearchEntry::new("用户与凭据", "users credentials accounts yonghu pingju", 8, 4, 2),
    SearchEntry::new("存储池与快照", "storage pool snapshots cunchuchi kuaizhao", 6, 5, 2),
    SearchEntry::new("已安装应用", "installed apps yingyong applist", 7, 6, 2),
    SearchEntry::new("更新历史", "updates history gengxin lishi", 11, 7, 2),
    SearchEntry::new("疑难解答", "troubleshooting diagnostics yinan jieda", 11, 8, 2),
    SearchEntry::new("环境变量", "environment variables env huanjing bianliang", 8, 9, 2),

    // ---------------- 三级：系统状态（tab 0） ----------------
    SearchEntry::new("文件历史记录", "file history beifen lishi fujian", 0, 0, 3),
    SearchEntry::new("备份位置", "backup location beifen weizhi", 0, 0, 3),
    SearchEntry::new("系统恢复", "system restore xitong huifu", 0, 0, 3),
    SearchEntry::new("恢复", "reset restore chongzhi huifu", 0, 0, 3),
    SearchEntry::new("工作文件夹", "work folder sync gongzuo wenjianjia", 0, 0, 3),
    SearchEntry::new("搜索索引", "search index sousuo suoyin", 0, 0, 3),

    // ---------------- 三级：显示与外观（tab 1） ----------------
    SearchEntry::new("桌面壁纸", "wallpaper bizhi zhuomian", 1, 0, 3),
    SearchEntry::new("添加图片", "add image wallpaper tianjia tupian", 1, 0, 3),
    SearchEntry::new("主题", "theme dark light zhuti shense qianse", 1, 0, 3),
    SearchEntry::new("强调色", "accent color qiangdiao se", 1, 0, 3),
    SearchEntry::new("状态栏透明度", "status bar opacity toumingdu zhuangtailan", 1, 0, 3),
    SearchEntry::new("玻璃效果强度", "glass blur strength boli xiaoguo", 1, 0, 3),
    SearchEntry::new("减少透明度", "reduce transparency jianshao toumingdu", 1, 0, 3),
    SearchEntry::new("恢复默认壁纸", "reset wallpaper huifu moren bizhi", 1, 0, 3),
    SearchEntry::new("分辨率", "resolution fenbianlv", 1, 0, 3),
    SearchEntry::new("界面缩放", "scale ui jiemian suofang", 1, 0, 3),
    SearchEntry::new("刷新率", "refresh rate shuaxinlv", 1, 0, 3),
    SearchEntry::new("夜间护眼", "night light yanjian huhu", 1, 0, 3),
    SearchEntry::new("颜色配置文件", "color profile yanse peizhi", 1, 0, 3),
    SearchEntry::new("系统字体", "system font ziti", 1, 0, 3),
    SearchEntry::new("字体大小", "font size ziti daxiao", 1, 0, 3),
    SearchEntry::new("窗口按钮风格", "window buttons chuangkou anniu fengge", 1, 0, 3),
    SearchEntry::new("滚动条风格", "scrollbar gundongtiao fengge", 1, 0, 3),
    SearchEntry::new("任务栏模式", "taskbar dock renwulan moshi", 1, 0, 3),
    SearchEntry::new("Dock 位置", "dock position weizhi", 1, 0, 3),
    SearchEntry::new("自动隐藏 Dock", "auto hide dock zidong yincang", 1, 0, 3),
    SearchEntry::new("Dock 图标放大", "dock magnify icon fangda", 1, 0, 3),

    // ---------------- 三级：声音（tab 2） ----------------
    SearchEntry::new("输出设备", "output device shuchu shebei", 2, 0, 3),
    SearchEntry::new("主音量", "volume main zhuyinliang", 2, 0, 3),
    SearchEntry::new("左右平衡", "balance pingheng zuoyou", 2, 0, 3),
    SearchEntry::new("输入设备", "input device shuru shebei maikefeng", 2, 0, 3),
    SearchEntry::new("输入音量", "input volume shuru yinliang", 2, 0, 3),
    SearchEntry::new("降噪", "noise reduction jiangzao", 2, 0, 3),
    SearchEntry::new("提示音", "alert sound tishi yin", 2, 0, 3),
    SearchEntry::new("通知声音", "notification sound tongzhi shengyin", 2, 0, 3),
    SearchEntry::new("开机声音", "startup sound kaiji shengyin", 2, 0, 3),

    // ---------------- 三级：输入与设备（tab 3） ----------------
    SearchEntry::new("键盘布局", "keyboard layout jianpan buju", 3, 0, 3),
    SearchEntry::new("按键重复延迟", "key repeat delay chongfu yanchi", 3, 0, 3),
    SearchEntry::new("按键重复速度", "key repeat speed chongfu sudu", 3, 0, 3),
    SearchEntry::new("指针速度", "pointer speed zhizhen sudu", 3, 0, 3),
    SearchEntry::new("主按键", "primary button zhuanjian", 3, 0, 3),
    SearchEntry::new("自然滚动", "natural scroll ziran gundong", 3, 0, 3),
    SearchEntry::new("轻点点按", "tap to click qingdian dianan", 3, 0, 3),
    SearchEntry::new("已连接设备", "connected devices yilianjie shebei", 3, 0, 3),
    SearchEntry::new("插入设备时", "auto play autoplay charushebei", 3, 0, 3),
    SearchEntry::new("设备管理器", "device manager shebei guanliqi", 3, 0, 3),
    SearchEntry::new("蓝牙耳机", "bluetooth headset lanya erji", 3, 0, 3),

    // ---------------- 三级：网络与防火墙（tab 4） ----------------
    SearchEntry::new("以太网", "ethernet youxianwang", 4, 0, 3),
    SearchEntry::new("网络共享", "network sharing wangluo gongxiang", 4, 0, 3),
    SearchEntry::new("防火墙", "firewall fanghuoqiang", 4, 0, 3),
    SearchEntry::new("入站规则", "inbound rules ruzhan guize", 4, 0, 3),
    SearchEntry::new("应用联网权限", "app network permission lianwang quanxian", 4, 0, 3),
    SearchEntry::new("阻止的连接", "blocked connections zuzhi lianjie", 4, 0, 3),
    SearchEntry::new("允许远程连接", "remote desktop yuancheng lianjie", 4, 0, 3),
    SearchEntry::new("远程应用", "remote apps yuancheng yingyong", 4, 0, 3),
    SearchEntry::new("端口", "port duankou", 4, 0, 3),
    SearchEntry::new("代理", "proxy daili", 4, 0, 3),
    SearchEntry::new("DNS", "dns yuming jiexi", 4, 0, 3),

    // ---------------- 三级：电源（tab 5） ----------------
    SearchEntry::new("模式", "power mode moshi jieneng pingheng xingneng", 5, 0, 3),
    SearchEntry::new("电池百分比", "battery percentage dianchi baifenbi", 5, 0, 3),
    SearchEntry::new("接通电源时关闭显示器", "display off charger xianshiqi", 5, 0, 3),
    SearchEntry::new("使用电池时进入睡眠", "sleep battery shuimian", 5, 0, 3),
    SearchEntry::new("合上盖子时", "lid close hegai", 5, 0, 3),
    SearchEntry::new("按下电源键时", "power button dianyuanjian", 5, 0, 3),

    // ---------------- 三级：存储与备份（tab 6） ----------------
    SearchEntry::new("根文件系统", "root filesystem fat32 gen wenjian", 6, 0, 3),
    SearchEntry::new("磁盘使用", "disk usage cipan shiyong", 6, 0, 3),
    SearchEntry::new("存储感知", "storage sense cunchu ganzhi", 6, 0, 3),
    SearchEntry::new("存储池", "storage pool cunchuchi", 6, 0, 3),
    SearchEntry::new("文件历史记录", "file history beifen lishi", 6, 0, 3),
    SearchEntry::new("备份位置", "backup location beifen weizhi", 6, 0, 3),
    SearchEntry::new("系统快照", "system snapshot kuaizhao", 6, 0, 3),
    SearchEntry::new("恢复", "reset restore chongzhi huifu", 6, 0, 3),
    SearchEntry::new("工作文件夹", "work folder sync gongzuo wenjianjia", 6, 0, 3),
    SearchEntry::new("搜索索引", "search index sousuo suoyin", 6, 0, 3),
    SearchEntry::new("同步中心", "sync center tongbu zhongxin", 6, 0, 3),

    // ---------------- 三级：应用与默认项（tab 7） ----------------
    SearchEntry::new("网页浏览器", "default browser liulanqi", 7, 0, 3),
    SearchEntry::new("文本文件", "default text editor wenben", 7, 0, 3),
    SearchEntry::new("图片", "default image tupian", 7, 0, 3),
    SearchEntry::new("音乐", "default music yinyue", 7, 0, 3),
    SearchEntry::new("登录后恢复上次打开的窗口", "restore windows session huifu chuangkou", 7, 0, 3),
    SearchEntry::new("自动更新应用", "auto update apps zidong gengxin", 7, 0, 3),
    SearchEntry::new("仅允许来自软件中心的应用", "software center only ruanjian zhongxin", 7, 0, 3),
    SearchEntry::new("打开软件中心", "open software center ruanjian zhongxin", 7, 0, 3),

    // ---------------- 三级：账户与安全（tab 8） ----------------
    SearchEntry::new("我的账户", "my account wode zhanghu", 8, 0, 3),
    SearchEntry::new("登录选项", "sign in options denglu xuanxiang", 8, 0, 3),
    SearchEntry::new("修改密码", "change password xiugai mima", 8, 0, 3),
    SearchEntry::new("已保存的凭据", "saved credentials pingju", 8, 0, 3),
    SearchEntry::new("使用系统密钥链", "system keychain miyaolian", 8, 0, 3),
    SearchEntry::new("系统盘加密", "disk encryption jiami xitongpan", 8, 0, 3),
    SearchEntry::new("恢复密钥", "recovery key huifu miyao", 8, 0, 3),
    SearchEntry::new("U 盘加密", "usb encryption upan jiami", 8, 0, 3),
    SearchEntry::new("安全启动", "secure boot anquan qidong", 8, 0, 3),
    SearchEntry::new("权限审计", "permission audit quanxian shenji", 8, 0, 3),
    SearchEntry::new("应用权限", "app permissions quanxian", 8, 0, 3),

    // ---------------- 三级：时间与区域（tab 9） ----------------
    SearchEntry::new("自动设置时间", "auto time shijian", 9, 0, 3),
    SearchEntry::new("自动设置时区", "auto timezone shiqu", 9, 0, 3),
    SearchEntry::new("时区", "timezone shiqu", 9, 0, 3),
    SearchEntry::new("时间制式", "time format 24h shijian zhishi", 9, 0, 3),
    SearchEntry::new("显示秒", "show seconds miaoshu", 9, 0, 3),
    SearchEntry::new("日期格式", "date format riqi", 9, 0, 3),
    SearchEntry::new("每周第一天", "first day week xingqi", 9, 0, 3),
    SearchEntry::new("系统语言", "language yuyan", 9, 0, 3),
    SearchEntry::new("区域格式", "region format quyu", 9, 0, 3),

    // ---------------- 三级：辅助功能（tab 10） ----------------
    SearchEntry::new("减少透明度", "reduce transparency jianshao toumingdu", 10, 0, 3),
    SearchEntry::new("减少动画", "reduce motion animation jianshao donghua", 10, 0, 3),
    SearchEntry::new("高对比度", "high contrast gaoduibidu", 10, 0, 3),
    SearchEntry::new("文字大小", "text size wenzi daxiao", 10, 0, 3),
    SearchEntry::new("指针大小", "cursor size zhizhen daxiao", 10, 0, 3),
    SearchEntry::new("单声道音频", "mono audio danshengdao", 10, 0, 3),
    SearchEntry::new("提示音视觉提醒", "visual alerts tishi yin", 10, 0, 3),
    SearchEntry::new("显示字幕", "captions subtitles xianshi zimu", 10, 0, 3),
    SearchEntry::new("屏幕朗读", "screen reader pingmu langdu", 10, 0, 3),
    SearchEntry::new("粘滞键", "sticky keys nianzhijian", 10, 0, 3),
    SearchEntry::new("慢速键", "slow keys mansujian", 10, 0, 3),
    SearchEntry::new("键盘导航", "keyboard navigation jianpan daohang", 10, 0, 3),

    // ---------------- 三级：系统与诊断（tab 11） ----------------
    SearchEntry::new("设备信息", "device info shebei xinxi", 11, 0, 3),
    SearchEntry::new("设备名称", "device name shebei mingcheng", 11, 0, 3),
    SearchEntry::new("系统版本", "system version xitong banben", 11, 0, 3),
    SearchEntry::new("内核", "kernel nehe", 11, 0, 3),
    SearchEntry::new("处理器", "cpu processor chuliqi", 11, 0, 3),
    SearchEntry::new("内存", "memory neicun", 11, 0, 3),
    SearchEntry::new("系统盘", "system disk xitongpan", 11, 0, 3),
    SearchEntry::new("首次启动向导", "first boot wizard shouci", 11, 0, 3),
    SearchEntry::new("恢复环境", "recovery environment huifu huanjing", 11, 0, 3),
    SearchEntry::new("系统更新", "system update xitong gengxin", 11, 0, 3),
    SearchEntry::new("故障诊断", "diagnostics guzhang zhenduan", 11, 0, 3),

    // ---------------- 三级：Wi-Fi（sub 1） ----------------
    SearchEntry::new("无线网卡", "wireless adapter wuxian wangka", 4, 1, 3),
    SearchEntry::new("可用网络", "available networks keyong wangluo", 4, 1, 3),
    SearchEntry::new("自动连接已知网络", "auto connect known zidong lianjie", 4, 1, 3),
    SearchEntry::new("随机硬件地址", "random mac suiji dizhi", 4, 1, 3),
    SearchEntry::new("已保存的网络", "saved networks baocun wangluo", 4, 1, 3),
    SearchEntry::new("连接偏好", "connection preferences lianjie pianhao", 4, 1, 3),

    // ---------------- 三级：VPN（sub 2） ----------------
    SearchEntry::new("已添加的 VPN", "vpn profiles yitianjia", 4, 2, 3),
    SearchEntry::new("添加 VPN 连接", "add vpn tianjia lianjie", 4, 2, 3),
    SearchEntry::new("服务器地址", "server address fuwuqi dizhi", 4, 2, 3),
    SearchEntry::new("流量策略", "traffic policy liuliang celue zuzhi jinzhi vpn", 4, 2, 3),

    // ---------------- 三级：防火墙规则（sub 3） ----------------
    SearchEntry::new("启用防火墙", "enable firewall qiyong fanghuoqiang", 4, 3, 3),
    SearchEntry::new("搜索规则", "search rules sousuo guize", 4, 3, 3),
    SearchEntry::new("规则名称", "rule name guize mingcheng", 4, 3, 3),
    SearchEntry::new("方向", "direction fangxiang", 4, 3, 3),
    SearchEntry::new("动作", "action dongzuo yunxu zuzhi jinzhi allow block", 4, 3, 3),
    SearchEntry::new("TCP 端口", "tcp port duankou", 4, 3, 3),
    SearchEntry::new("添加规则", "add rule tianjia guize", 4, 3, 3),
    SearchEntry::new("规则列表", "rule list guize liebiao", 4, 3, 3),
    SearchEntry::new("默认策略", "default policy moren celue", 4, 3, 3),

    // ---------------- 三级：用户与凭据（sub 4） ----------------
    SearchEntry::new("用户列表", "users list yonghu", 8, 4, 3),
    SearchEntry::new("添加用户", "add user tianjia yonghu", 8, 4, 3),
    SearchEntry::new("用户名", "username yonghuming", 8, 4, 3),
    SearchEntry::new("权限模型", "permission model quanxian moxing", 8, 4, 3),
    SearchEntry::new("角色预设", "role preset juese yushe", 8, 4, 3),
    SearchEntry::new("管理用户", "manage users guanli yonghu", 8, 4, 3),
    SearchEntry::new("写入系统区", "write system xieru", 8, 4, 3),
    SearchEntry::new("读取环境", "read env duqu huanjing", 8, 4, 3),
    SearchEntry::new("管理设备", "manage devices guanli shebei", 8, 4, 3),
    SearchEntry::new("安装应用", "install apps anzhuang yingyong", 8, 4, 3),
    SearchEntry::new("审计日志", "audit log shenji rizhi", 8, 4, 3),

    // ---------------- 三级：存储池与快照（sub 5） ----------------
    SearchEntry::new("添加磁盘", "add disk tianjia cipan", 6, 5, 3),
    SearchEntry::new("数据保护", "data protection shuju baohu", 6, 5, 3),
    SearchEntry::new("立即创建快照", "create snapshot kuaizhao", 6, 5, 3),
    SearchEntry::new("快照列表", "snapshot list kuaizhao liebiao", 6, 5, 3),
    SearchEntry::new("自动保护", "auto snapshot zidong baohu", 6, 5, 3),

    // ---------------- 三级：已安装应用（sub 6） ----------------
    SearchEntry::new("搜索应用", "search apps sousuo yingyong", 7, 6, 3),
    SearchEntry::new("读写文档", "docs permission duxie wendang", 7, 6, 3),
    SearchEntry::new("访问网络", "network permission fangwen wangluo", 7, 6, 3),
    SearchEntry::new("读取环境变量", "env permission duqu huanjing bianliang", 7, 6, 3),
    SearchEntry::new("权限配置", "permission config quanxian peizhi", 7, 6, 3),
    SearchEntry::new("卸载", "uninstall xiezai", 7, 6, 3),
    SearchEntry::new("文件", "files app wenjian", 7, 6, 3),
    SearchEntry::new("终端", "terminal app zhongduan", 7, 6, 3),
    SearchEntry::new("浏览器", "browser app liulanqi", 7, 6, 3),
    SearchEntry::new("文本编辑", "editor app wenben bianji", 7, 6, 3),

    // ---------------- 三级：更新历史（sub 7） ----------------
    SearchEntry::new("检查更新", "check update jiancha gengxin", 11, 7, 3),
    SearchEntry::new("更新通道", "update channel tongdao", 11, 7, 3),
    SearchEntry::new("更新失败时", "auto rollback huigun shibai", 11, 7, 3),
    SearchEntry::new("更新策略", "update policy celue", 11, 7, 3),

    // ---------------- 三级：疑难解答（sub 8） ----------------
    SearchEntry::new("重新检测", "rerun diagnostics chongxin jiance", 11, 8, 3),
    SearchEntry::new("检测项目", "checks jiance xiangmu", 11, 8, 3),
    SearchEntry::new("结果", "results jieguo", 11, 8, 3),
    SearchEntry::new("崩溃记录", "crash records bengkui jilu", 11, 8, 3),

    // ---------------- 三级：环境变量（sub 9） ----------------
    SearchEntry::new("能力隔离", "capability isolation nengli geli env", 8, 9, 3),
    SearchEntry::new("用户变量", "user variables yonghu bianliang", 8, 9, 3),
    SearchEntry::new("系统变量", "system variables xitong bianliang", 8, 9, 3),
    SearchEntry::new("搜索名称或值", "search env name value sousuo", 8, 9, 3),
    SearchEntry::new("新建变量", "new variable xinjian bianliang", 8, 9, 3),
    SearchEntry::new("作用域", "scope zuoyongyu", 8, 9, 3),
    SearchEntry::new("可见范围", "visibility kejian fanwei", 8, 9, 3),
    SearchEntry::new("变量列表", "variable list bianliang liebiao", 8, 9, 3),
    SearchEntry::new("导入与导出", "import export daoru daochu", 8, 9, 3),
    SearchEntry::new("复制到剪贴板", "copy clipboard fuzhi jianteiban", 8, 9, 3),
];

/// ASCII 无关大小写的字节包含匹配（中文 UTF-8 字节按原样比较）。
pub(crate) fn contains_ci(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > hay.len() {
        return false;
    }
    let mut i = 0usize;
    while i + needle.len() <= hay.len() {
        let mut j = 0usize;
        while j < needle.len() && hay[i + j].to_ascii_lowercase() == needle[j].to_ascii_lowercase() {
            j += 1;
        }
        if j == needle.len() {
            return true;
        }
        i += 1;
    }
    false
}

/// 单个索引条目对查询的匹配分数；`None` 表示不匹配。
/// 分数越小排得越前：标题精确 0、标题前缀 10、标题包含 20、仅关键词命中 30。
pub fn entry_score(entry: &SearchEntry, query: &str) -> Option<u16> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let label = entry.label.as_bytes();
    for token in q.as_bytes().split(|b| *b == b' ' || *b == b'\t') {
        if token.is_empty() {
            continue;
        }
        if !contains_ci(label, token) && !contains_ci(entry.keys.as_bytes(), token) {
            return None;
        }
    }
    let qb = q.as_bytes();
    let score = if label.len() == qb.len() && contains_ci(label, qb) {
        0
    } else if label.len() > qb.len() && contains_ci(&label[..qb.len()], qb) {
        10
    } else if contains_ci(label, qb) {
        20
    } else {
        30
    };
    Some(score)
}

/// 搜索所有层级：返回（命中总数，写入 `out` 的结果数）。
/// `out` 按分数、再按索引顺序排列，最多填满 `out.len()` 项。
pub fn search(query: &str, out: &mut [usize]) -> (usize, usize) {
    let cap = out.len().min(SEARCH_MAX_RESULTS);
    let mut scores = [u16::MAX; SEARCH_MAX_RESULTS];
    let mut shown = 0usize;
    let mut total = 0usize;
    let mut idx = 0usize;
    while idx < SETTINGS_SEARCH_INDEX.len() {
        if let Some(sc) = entry_score(&SETTINGS_SEARCH_INDEX[idx], query) {
            total += 1;
            if cap > 0 {
                let mut pos = shown;
                if pos > cap {
                    pos = cap;
                }
                while pos > 0 && (scores[pos - 1] > sc || (scores[pos - 1] == sc && out[pos - 1] > idx)) {
                    if pos < cap {
                        scores[pos] = scores[pos - 1];
                        out[pos] = out[pos - 1];
                    }
                    pos -= 1;
                }
                if pos < cap {
                    scores[pos] = sc;
                    out[pos] = idx;
                    if shown < cap {
                        shown += 1;
                    }
                }
            }
        }
        idx += 1;
    }
    (total, shown)
}

pub fn level_label(level: u8) -> &'static str {
    match level {
        1 => "一级",
        2 => "二级",
        _ => "三级",
    }
}

pub(crate) fn entry_parent(entry: &SearchEntry) -> &'static str {
    if (entry.tab as usize) < SETTINGS_NAV.len() {
        SETTINGS_NAV[entry.tab as usize].2
    } else {
        ""
    }
}

pub(crate) fn entry_sub_title(entry: &SearchEntry) -> Option<&'static str> {
    let sub = SettingsSub::from_u8(entry.sub);
    if sub == SettingsSub::None {
        None
    } else {
        Some(settings_sub_parent(sub).2)
    }
}

// ---- 浮层几何（绘制与点击共用） ----

fn current_results(d: &Desktop) -> (usize, [usize; SEARCH_MAX_RESULTS]) {
    let mut out = [0usize; SEARCH_MAX_RESULTS];
    let q = d.settings_ui.inputs.sidebar.as_str();
    let (total, shown) = search(q, &mut out);
    (if shown > 0 { total.max(shown) } else { total }, out)
}

pub(crate) fn panel_rect(d: &Desktop, shown: usize) -> Rect {
    let sr = d.settings_search_rect();
    let win = d.settings_win();
    let x = sr.origin.x.0;
    let w = 380u16.min(win.origin.x.0.saturating_add(win.w.0).saturating_sub(x + 12));
    let body = if shown == 0 { 26 } else { shown as u16 * 46 + 4 };
    rect(x, sr.origin.y.0.saturating_add(sr.h.0).saturating_add(6), w, 30u16.saturating_add(body))
}

pub(crate) fn result_rect(d: &Desktop, shown: usize, i: usize) -> Rect {
    let p = panel_rect(d, shown);
    rect(
        p.origin.x.0.saturating_add(4),
        p.origin.y.0.saturating_add(30 + i as u16 * 46),
        p.w.0.saturating_sub(8),
        42,
    )
}

/// 当前查询一共命中 / 展示多少项。
pub(crate) fn current_result_counts(d: &Desktop) -> (usize, usize) {
    let q = d.settings_ui.inputs.sidebar.as_str();
    let mut out = [0usize; SEARCH_MAX_RESULTS];
    search(q, &mut out)
}

/// 当前侧栏搜索浮层是否可见。
pub(crate) fn overlay_visible(d: &Desktop) -> bool {
    d.settings_ui.inputs.is_focus(INPUT_SIDEBAR) && !d.settings_ui.inputs.sidebar.is_empty()
}

/// 屏幕坐标是否落在搜索浮层内部（含空白区，避免点击穿透到下方页面）。
pub(crate) fn panel_contains(d: &Desktop, x: u16, y: u16) -> bool {
    if !overlay_visible(d) {
        return false;
    }
    let (_, shown) = current_result_counts(d);
    hit_rect(panel_rect(d, shown), x, y)
}

/// 屏幕坐标命中的结果下标（0..shown）。
pub(crate) fn result_index_at(d: &Desktop, x: u16, y: u16) -> Option<usize> {
    if !overlay_visible(d) {
        return None;
    }
    let (_, shown) = current_result_counts(d);
    let mut i = 0usize;
    while i < shown {
        if hit_rect(result_rect(d, shown, i), x, y) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// 屏幕坐标命中的索引条目下标（`SETTINGS_SEARCH_INDEX`）。
pub(crate) fn result_entry_at(d: &Desktop, x: u16, y: u16) -> Option<usize> {
    let pos = result_index_at(d, x, y)?;
    let (_, out) = current_results(d);
    if pos < SEARCH_MAX_RESULTS {
        Some(out[pos])
    } else {
        None
    }
}

/// 点击结果后跳转：切换一级 tab 与二级子页、复位滚动、清空搜索并收起浮层。
pub(crate) fn navigate_entry(d: &mut Desktop, entry_idx: usize) {
    if entry_idx >= SETTINGS_SEARCH_INDEX.len() {
        return;
    }
    let e = SETTINGS_SEARCH_INDEX[entry_idx];
    d.settings_tab = e.tab.min((SETTINGS_NAV.len() - 1) as u8);
    d.settings_ui.sub = e.sub;
    d.settings_scroll = 0;
    d.settings_ui.dd.open = false;
    d.settings_ui.inputs.sidebar.clear();
    d.settings_ui.inputs.blur();
}

fn hit_rect(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0
        && x < r.origin.x.0.saturating_add(r.w.0)
        && y >= r.origin.y.0
        && y < r.origin.y.0.saturating_add(r.h.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_covers_all_three_levels() {
        let l1 = SETTINGS_SEARCH_INDEX.iter().filter(|e| e.level == 1).count();
        let l2 = SETTINGS_SEARCH_INDEX.iter().filter(|e| e.level == 2).count();
        let l3 = SETTINGS_SEARCH_INDEX.iter().filter(|e| e.level == 3).count();
        assert_eq!(l1, 12, "一级功能必须覆盖全部 12 个侧栏主页");
        assert_eq!(l2, 9, "二级功能必须覆盖全部 9 个子页");
        assert!(l3 >= 120, "三级设置项索引不应少于 120 条，实际 {l3}");
        // 侧栏每个一级标题都在索引里。
        for (_, _, label) in SETTINGS_NAV {
            assert!(SETTINGS_SEARCH_INDEX.iter().any(|e| e.level == 1 && e.label == label), "缺一级索引：{label}");
        }
        // 每个二级子页都在索引里，且挂到正确的父 tab。
        for code in 1..=9u8 {
            let sub = SettingsSub::from_u8(code);
            let (parent, _, title) = settings_sub_parent(sub);
            assert!(
                SETTINGS_SEARCH_INDEX
                    .iter()
                    .any(|e| e.level == 2 && e.sub == code && e.tab == parent && e.label == title),
                "缺二级索引：{title}"
            );
        }
    }

    #[test]
    fn every_entry_can_be_found_by_its_own_label() {
        for (idx, e) in SETTINGS_SEARCH_INDEX.iter().enumerate() {
            let mut out = [0usize; SEARCH_MAX_RESULTS];
            let (_, shown) = search(e.label, &mut out);
            assert!(shown > 0, "搜不到自己的标题：{}", e.label);
            assert!(
                out[..shown].iter().any(|&v| v == idx),
                "标题「{}」命中前 {shown} 项里没有它自己",
                e.label
            );
        }
    }

    #[test]
    fn ascii_keywords_find_chinese_settings() {
        let cases = [
            ("wifi", 4, 1),
            ("vpn", 4, 2),
            ("huanjing", 8, 9),
            ("bizhi", 1, 0),
            ("zidong gengxin", 7, 0),
            ("kuaizhao", 6, 5),
            ("yonghu", 8, 4),
            ("jinzhi", 4, 2),
        ];
        for (q, tab, sub) in cases {
            let mut out = [0usize; SEARCH_MAX_RESULTS];
            let (total, shown) = search(q, &mut out);
            assert!(total > 0 && shown > 0, "关键词 {q} 应有结果");
            let hit = out[..shown]
                .iter()
                .any(|&i| SETTINGS_SEARCH_INDEX[i].tab == tab && SETTINGS_SEARCH_INDEX[i].sub == sub);
            assert!(hit, "关键词 {q} 的前 {shown} 项应包含 tab={tab} sub={sub}");
        }
    }
}