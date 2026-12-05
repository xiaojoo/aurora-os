# Aurora OS CLI/Shell 企业级现代化专项方案
> 从固定命令分发器到生产级交互终端
版本 1.0 · 2026-12-05 · 依据 user/shell 仓库实现(registry.rs、parser.rs、main.rs)实测编写

> **仓库内整理稿**:本文件是桌面上那份 docx 的 Markdown 版,已按 2026-12-05 的仓库实测核对并修订。
> 修订项与仍为【推断】的条目见文末《核对与修订记录》。行数口径统一 wc -l。
## 1 现状基线与差距总览
本文档聚焦 user/shell 一个 crate,是对服务器版开发文档的补充 —— 那份文档覆盖内核与系统服务,没有专门给用户态 shell 单独立 WP。本章把 shell 的现状与生产级 CLI(以 bash/zsh + coreutils 的运维习惯为参照)逐项对比。
### 1.1 已具备能力(实测)

| 能力 | 现状 |
|---|---|
| 内置命令 | **35 条**（dispatch 里的 CMD_* 常量正好 35 个）：help echo ping lsdev devctl whoami id part clear grep stat head tail file uname arch meminfo nslookup write ip abi exit run ps free top ls cat cd pwd kill dmesg lspci uptime sleep。**核对注**：原稿列表里的 wc **不存在**（registry.rs 里没有 cmd_wc，也没有 CMD_WC）；route / neigh 不是顶层命令，是 ip route / ip neigh 两个子命令（cmd_ip 里按首字母分发）|
| 管道 | split_pipe 已实现(ADR-155),交互模式与脚本模式共用同一条执行路径(run_segments 函数) |
| 重定向 | redir.rs **已接线**：main.rs 的 run_one_redirected / run_one_redirected_with_stdin 调 redir::strip，> >> < 三种都走产品路径。**核对注**：原稿写"尚在推进中"是**旧状态**——该模块头部还留着半句旧话，别拿它当现状 |
| 脚本模式(sh -c 风格) | main.rs **813 行**起（rt::args_at 那一行）:若 StartupInfo 页带 argv,执行一次后退出;按 ; 分隔多条命令,空段跳过不产生输出 |
| 行内中断 | Ctrl+C 丢弃已键入内容、回显 ^C、重给提示符（ctrl_c 函数在 main.rs:743；732 是它的文档注释起点） |
| 外部程序 | 以 / 开头的命令走 cmd_external,支持管道段里混合外部程序(run_external_pipeline) |

### 1.2 缺口清单与影响

| 缺口 | 生产 CLI 的样子 | 缺失的实际影响 |
|---|---|---|
| 退出码 $? | 每条命令有退出码,脚本可据此判断成败 | dispatch 当前返回 bool(是否继续主循环),不是"成功/失败"语义,自动化脚本无法判断上一条命令是否成功 |
| 环境变量 | export VAR=val、$VAR 展开、$PATH | 没有变量存储,没有展开逻辑,所有参数都是字面值 |
| 命令历史 | 上下箭头翻历史、Ctrl+R 搜索 | main.rs 没有 history/readline 相关代码,每次重敲完整命令 |
| 别名 | alias ll='ls -l' | 没有 alias 机制,常用命令缩写无法自定义 |
| 通配符展开 | rm *.log、cp dir/*.txt dest/ | parser.rs 只认空格与双引号切分,* 作为字面字符传给命令 |
| 作业控制 | & 后台执行、jobs/fg/bg、Ctrl+Z | 所有命令同步阻塞执行完才回到提示符,没有后台概念 |
| 脚本控制流 | 变量赋值、if/for/while | 已有的脚本模式只能顺序执行固定命令,不能根据条件分支 |
| Tab 补全 | 命令名、路径补全 | 没有 completion 相关代码,每个命令/路径都要打全 |

### 1.3 架构性约束:静态重定位下为何不能用函数指针表
registry.rs 开头写明了关键约束,本文档后续所有设计方案都必须遵守:内核镜像基址在 4 GiB 之上,relocation-model=static 加小代码模型之下,凡是"把一个地址当作值"的形状 —— 函数指针存进表、运行期变址读表、枚举 match 降成的跳转表 —— 都会退化成 R_X86_64_32S 绝对重定位,链接期就炸。链接期被证明安全的形状只有三种:const 字节数组折成的 immediate 比较、call rel32 的直接调用、RIP 相对 lea。
这意味着 dispatch 必须保持"编译期展开的匹配链 + 直接调用"的形状。本文档第 6 章(别名)、第 10 章(补全)的设计都要在 dispatch 前面套一层间接查找,而不能改变 dispatch 本身的结构。
## 2 优先级排序与分期
按运维日常依赖程度与实现代价两个维度排序,不是按感觉上"应该先做什么"。排序结论:退出码 > 环境变量 > 历史 > 别名 > 通配符 > 脚本控制流 > Tab补全 > 作业控制。
### 2.1 排序依据

| WP | 依赖程度 | 实现代价 |
|---|---|---|
| 退出码 $? | 极高:任何自动化脚本/健康检查都依赖它判断命令成败 | 低:只改 dispatch 返回值语义 + ShellState 新增一个字段 |
| 环境变量 | 高:PATH、配置传递是运维脚本的基本假设 | 中:静态容量表 + parser.rs 的 $ 展开逻辑 |
| 命令历史 | 高:日常交互效率的核心,但不影响脚本自动化 | 中:环形缓冲 + 按键处理改动 |
| 别名 | 中:提升交互效率,但有替代方案(直接敲全名) | 低:固定容量表 + dispatch 前置展开一层 |
| 通配符展开 | 中:批量文件操作常用,但当前命令集本身对文件操作覆盖有限 | 中:依赖 VFS readdir,范围裁剪到单层 * 才可控 |
| 脚本控制流 | 中:已有顺序脚本模式,条件/循环是增量价值而非从零开始 | 中高:需要在现有 ; 分隔基础上扩展语法 |
| Tab 补全 | 中:提升交互效率,命令名补全成本低、路径补全依赖 VFS | 低(命令名)/中(路径) |
| 作业控制 | 中低:服务器场景更依赖 host-svc 的服务监督而非 shell 内后台任务 | 高:需要新增进程句柄登记表与新 syscall |

### 2.2 分期:P0 零 syscall 变更 / P1 需新 syscall / P2 需新机制

| 分期 | 内容 |
|---|---|
| P0 | 退出码($? / 第3章)、环境变量(第4章)、命令历史(第5章)、别名(第6章)—— 均在用户态 shell 自己的内存里完成,不触碰内核 syscall 表,可独立实施验证 |
| P1 | 通配符展开(第7章,需 readdir 能力,内核已有 VFS 操作集但 shell 侧未调用)、Tab 补全的路径部分(第10章,同样依赖 readdir) |
| P2 | 脚本控制流(第9章,需要在现有脚本模式语法上扩展,属于用户态设计但改动面大)、作业控制(第8章,需要新增进程句柄登记表与新 syscall,改动面最大) |

建议实施顺序:P0 四项全部做完并验证后,再评估 P1/P2 是否纳入计划 —— 这与服务器版开发文档的里程碑节奏一致,不单独起冲突的排期。
## 3 退出码与 $?
这是性价比最高的一项:改动面最小,但是其余自动化能力(健康检查脚本、CI 探针)的基础设施。
### 3.1 Linux 惯例
每个命令执行后留下一个 0-255 的退出码,0 表示成功,非 0 表示具体失败原因;bash 把它存进 $? 变量,脚本用 if [ $? -eq 0 ]; then 之类的语句判断。这个约定足够简单,但生产环境的几乎所有自动化脚本都依赖它存在。
### 3.2 改造方案
当前 dispatch 返回 bool,语义是"是否继续主循环"(true=继续,false=收到退出请求),这与"命令是否成功"是两件不同的事,不能直接复用。方案:
ShellState(main.rs)新增字段 last_status: u8,默认 0
每个命令处理函数(cmd_ls/cmd_cat/...)在现有返回 bool 之外,额外把成败结果写入 ctx.st.last_status —— 不改变函数签名,只在函数体内多一行赋值,保持对现有调用方的兼容
新增内置命令 echo $?(复用现有 echo 的 $ 展开逻辑,见第 4 章)读取 last_status 并打印
脚本模式(; 分隔多条命令)的每一段执行完都刷新 last_status,供下一段读取
### 3.3 代码示例

~~~
// user/shell/src/main.rs,ShellState 结构扩展(设计提案) / pub struct ShellState { /     // ...既有字段(管道 sink 缓冲等)保持不变... /     pub last_status: u8,   // 新增:0=成功,非0=失败原因码 / } /   / // registry.rs,命令处理函数内的改动示例(以 cmd_cat 为例) / fn cmd_cat(c: &Ctx) -> bool { /     match open_and_read(c.p.args.get(0)) { /         Ok(data) => { con_write(c.h, &data); c.st.last_status = 0; } /         Err(_) => { /             con_write(c.h, msg(M_CAT_USAGE)); /             c.st.last_status = 1;   // 新增:标记失败 /         } /     } /     true   // 既有的"继续主循环"语义不变 / }
~~~

### 3.4 判据与变异

| 判据 | 变异负样本 |
|---|---|
| 成功命令后 $? 为 0 | 故意让成功路径也写入非 0,判据应检测到 $? 不为 0 |
| 失败命令(如 cat 不存在的文件)后 $? 为非 0 | 故意忘记在错误分支写 last_status,判据应检测到失败命令后 $? 仍为上一次成功的 0 |
| 脚本模式下 ; 分隔的每一段都正确反映自己的 last_status,不被下一段覆盖前读到 | 故意在读取 $? 之前就执行了下一段命令,判据应检测到读到的是错误的值 |

工作量估计:0.5 人月(含全部 35 条命令逐一补充 last_status 赋值与判据覆盖)。
## 4 环境变量与 export
没有环境变量意味着 PATH、配置传递这些运维脚本的基本假设都不成立。这是 P0 里工作量最大的一项,但价值也最高。
### 4.1 机制对比
bash 的环境变量是动态哈希表,变量名长度、数量、值长度都没有硬性上限(受限于进程地址空间)。Aurora 的既有设计原则是"静态容量、无堆分配"(parser.rs 的 Args 结构就是定长数组),环境变量表必须遵循同样的约束,不能直接照搬动态哈希表的做法。
### 4.2 静态容量环境表设计

~~~
// user/shell/src/env.rs(新文件,设计提案,对齐 parser.rs 的 Args 风格) / pub const ENV_MAX: usize = 32;        // 环境变量个数上限 / pub const ENV_NAME_LEN: usize = 16;   // 变量名长度上限 / pub const ENV_VALUE_LEN: usize = 64;  // 变量值长度上限 /   / pub struct EnvTable { /     names: [[u8; ENV_NAME_LEN]; ENV_MAX], /     name_lens: [usize; ENV_MAX], /     values: [[u8; ENV_VALUE_LEN]; ENV_MAX], /     value_lens: [usize; ENV_MAX], /     count: usize, / } /   / impl EnvTable { /     pub fn set(&mut self, name: &[u8], value: &[u8]) -> Result<(), EnvError> { /         if name.len() > ENV_NAME_LEN || value.len() > ENV_VALUE_LEN { /             return Err(EnvError::TooLong);   // 超限报错,不截断假装成功 /         } /         // 已存在则覆盖,否则在 count 位置新增;count==ENV_MAX 时拒绝 /         todo_find_or_append(name, value) /     } /     pub fn get(&self, name: &[u8]) -> Option<&[u8]> { todo_lookup(name) } / }
~~~

### 4.3 parser.rs 的 $ 展开改造
当前解析器只认空格和双引号,不识别 $。展开逻辑需要在 split_pipe 与 parse 之间插入一步,把 $VAR 替换为环境表里的值,替换后的结果再走既有的空格/引号切分 —— 这样不改变 parse 函数本身的切词逻辑,只是在它之前多一道处理:

~~~
// user/shell/src/parser.rs 扩展(设计提案) / /// 在空格/引号切分之前,把 $NAME 替换为环境表里的值。 / /// 未定义的变量展开为空串(与 bash 行为一致),不报错、不中断。 / /// 展开结果写入调用方提供的定长缓冲,超出容量时返回 Err 而非截断。 / pub fn expand_vars(line: &[u8], env: &EnvTable, out: &mut [u8; LINE_MAX]) -> Result<usize, ParseError> { /     // 逐字节扫描,遇到 $ 后读变量名(到下一个非字母数字/下划线字符为止) /     // 查表、拷贝替换值;其余字节原样拷贝 /     todo_scan_and_substitute(line, env, out) / }
~~~

### 4.4 代码示例:export 命令

~~~
// registry.rs 新增命令(设计提案) / fn cmd_export(c: &Ctx) -> bool { /     // 语法:export NAME=VALUE,复用现有 Args 的参数切分结果 /     let Some(arg) = c.p.args.get(0) else { /         con_write(c.h, msg(M_EXPORT_USAGE)); c.st.last_status = 1; return true; /     }; /     match split_name_value(arg) { /         Some((name, value)) => match c.st.env.set(name, value) { /             Ok(()) => c.st.last_status = 0, /             Err(_) => { con_write(c.h, msg(M_EXPORT_TOOLONG)); c.st.last_status = 1; } /         }, /         None => { con_write(c.h, msg(M_EXPORT_USAGE)); c.st.last_status = 1; } /     } /     true / }
~~~

### 4.5 判据与变异

| 判据 | 变异负样本 |
|---|---|
| export FOO=bar 后 echo $FOO 输出 bar | 故意不执行替换直接传字面值,判据应检测到输出是 $FOO 而非 bar |
| 未定义变量展开为空串,不报错、不中断命令执行 | 故意让未定义变量导致 parse 错误,判据应检测到命令被错误中断 |
| 变量名或值超过容量上限时 export 返回失败,不静默截断 | 故意截断超长值而不报错,判据应检测到被截断的值被静默接受 |
| 环境表满(ENV_MAX)后新增变量被拒绝,不覆盖已有变量或溢出 | 故意不检查 count 上限,判据应检测到数组越界或覆盖 |

工作量估计:1–1.5 人月(含静态环境表、$ 展开改造、export/unset/env 三个新命令与判据)。
## 5 命令历史
每天敲几十次命令的交互效率问题,不影响脚本自动化,但直接影响日常运维体验。
### 5.1 机制对比
bash 的 readline 库用动态数组存历史,支持无限增长(受 HISTSIZE 配置限制)、持久化到 ~/.bash_history、Ctrl+R 做模糊搜索。Aurora 的约束同第 4 章:静态容量、无堆分配,历史记录数量必须有固定上限,且不考虑跨会话持久化(当前没有对应的文件系统写入路径成熟到可以安全地频繁追加写)。
### 5.2 环形缓冲设计

~~~
// user/shell/src/history.rs(新文件,设计提案) / pub const HISTORY_MAX: usize = 32;       // 历史条目上限 / pub const HISTORY_LINE_LEN: usize = 128; // 单条命令长度上限,与 LINE_MAX 一致 /   / pub struct History { /     lines: [[u8; HISTORY_LINE_LEN]; HISTORY_MAX], /     lens: [usize; HISTORY_MAX], /     head: usize,     // 下一条写入位置(环形) /     count: usize,    // 已有条目数(<=HISTORY_MAX) /     cursor: Option<usize>,  // 当前浏览位置;None=不在浏览历史 / } /   / impl History { /     /// 新命令入队,环形覆盖最旧的一条(满了之后) /     pub fn push(&mut self, line: &[u8]) { /         let i = self.head; /         let n = line.len().min(HISTORY_LINE_LEN); /         self.lines[i][..n].copy_from_slice(&line[..n]); /         self.lens[i] = n; /         self.head = (self.head + 1) % HISTORY_MAX; /         self.count = (self.count + 1).min(HISTORY_MAX); /         self.cursor = None;   // 新命令提交后退出浏览状态 /     } / }
~~~

### 5.3 按键处理改造面
当前读行循环(main.rs)只处理普通字符、退格、Ctrl+C。方向键(上/下箭头)通常是多字节转义序列(如 ESC [ A),读行循环需要新增对这个序列的识别,识别后调用 History 的 cursor 移动并把对应历史行回填进当前输入缓冲区、重绘整行:

~~~
// main.rs 读行循环改造(设计提案,与现有 ctrl_c 函数并列) / fn handle_arrow_up(console: u64, line_buf: &mut [u8; LINE_MAX], line_len: &mut usize, hist: &mut History) { /     if let Some(prev) = hist.move_back() { /         redraw_line(console, line_buf, line_len, prev);   // 清除当前行、回显历史行 /     } /     // 没有更早的历史时不响应,不报错(与 bash 行为一致) / }
~~~

### 5.4 代码示例
在主循环提交命令处接入历史记录:

~~~
// main.rs,命令提交点(run_segments 调用之前)新增一行 / if !cmd.is_empty() { st.history.push(cmd); }  // 空行不计入历史,与 bash 一致 / run_segments(console, si_va, cmd, &mut st);
~~~

### 5.5 判据与变异

| 判据 | 变异负样本 |
|---|---|
| 按上箭头回显上一条命令,按下箭头回到更新的命令 | 故意不重绘行内容,判据应检测到屏幕显示与历史游标不一致 |
| 历史满 32 条后,新命令覆盖最旧一条,不丢失其余条目 | 故意不做环形覆盖、继续线性写导致越界,判据应检测到数组越界或崩溃 |
| 空行不计入历史 | 故意把空行也 push 进历史,判据应检测到历史里出现空条目 |

工作量估计:1 人月(含环形缓冲、按键处理改造、行重绘逻辑)。
## 6 别名与 alias
价值中等但实现代价低,适合作为 P0 阶段的"低垂果实"。
### 6.1 设计
固定容量别名表,在 dispatch 调用之前做一层展开 —— 这与第 4 章的环境变量展开是同一类改造模式(在不改变 dispatch 本身结构的前提下,前置一层查表替换):

~~~
// user/shell/src/alias.rs(新文件,设计提案) / pub const ALIAS_MAX: usize = 16; / pub const ALIAS_NAME_LEN: usize = 16; / pub const ALIAS_EXPANSION_LEN: usize = 64; /   / pub struct AliasTable { /     names: [[u8; ALIAS_NAME_LEN]; ALIAS_MAX], /     name_lens: [usize; ALIAS_MAX], /     expansions: [[u8; ALIAS_EXPANSION_LEN]; ALIAS_MAX], /     expansion_lens: [usize; ALIAS_MAX], /     count: usize, / } /   / /// 在 parser::parse 产出 cmd 之后、dispatch 之前调用: / /// 若 cmd 命中别名表,把 expansion 接到 cmd 位置重新解析一次。 / /// 只展开一层,不支持别名递归引用别名(与多数 shell 的默认行为一致,避免死循环)。 / pub fn expand_alias(cmd: &[u8], table: &AliasTable) -> Option<&[u8]> { /     table.lookup(cmd) / }
~~~

### 6.2 代码示例:alias 命令本身

~~~
// registry.rs 新增命令(设计提案) / fn cmd_alias(c: &Ctx) -> bool { /     // 语法:alias ll='ls -l' (本次先不支持引号内空格,按现有 Args 的双引号切分规则来) /     match split_name_value(c.p.args.get(0)) { /         Some((name, expansion)) => match c.st.aliases.set(name, expansion) { /             Ok(()) => c.st.last_status = 0, /             Err(_) => { con_write(c.h, msg(M_ALIAS_TOOLONG)); c.st.last_status = 1; } /         }, /         None => { con_write(c.h, msg(M_ALIAS_USAGE)); c.st.last_status = 1; } /     } /     true / }
~~~

### 6.3 判据与变异

| 判据 | 变异负样本 |
|---|---|
| alias ll='ls' 后敲 ll 等效于敲 ls | 故意不做展开替换,判据应检测到 ll 被当作未知命令 |
| 别名只展开一层,不支持递归引用导致死循环 | 故意允许递归展开,构造 a 指向 b、b 指向 a 的场景,判据应检测到死循环或栈溢出 |

工作量估计:0.5 人月。
## 7 通配符展开(glob)
这是 P1 的第一项,因为依赖内核侧的目录读取能力,不是单纯的用户态文本处理。
### 7.1 机制对比与范围裁剪
bash 的 glob 支持 *、?、[...] 字符类、**(部分 shell)递归匹配,实现在 glob(3) 库里,规则相当复杂。本方案大幅裁剪范围:只支持单层 * 通配(不支持 ? 单字符匹配、不支持字符类、不支持跨目录递归的 **),理由是当前命令集对文件操作的覆盖本身有限(没有 mv/cp,只有 ls/cat/stat/head/tail/file/write),过度设计通配符语法收益有限。
### 7.2 设计方案
通配符展开发生在参数切分之后、命令执行之前,对每个含 * 的参数调用目录读取、匹配、生成实际文件名列表 —— 这一步依赖 VFS 已有的 readdir 操作(文件系统 WP 已交付的操作集），shell 侧目前没有调用它:

~~~
// user/shell/src/glob.rs(新文件,设计提案) / pub const GLOB_MAX_MATCHES: usize = 16;   // 单次展开匹配文件数上限 /   / /// 仅支持单层 *,如 "*.log"、"data*"、"*"。 / /// 不含 * 的参数原样返回(不调用 readdir,避免无通配符时的多余系统调用)。 / pub fn expand_glob(pattern: &[u8], dir_handle: Handle, out: &mut [[u8; 32]; GLOB_MAX_MATCHES]) -> usize { /     if !pattern.contains(&b'*') { return 0; }   // 0 = 无需展开,调用方使用原始参数 /     let prefix_suffix = split_on_star(pattern);  // "*.log" -> ("", ".log") /     let mut n = 0; /     for entry in readdir_iter(dir_handle) {       // 复用现有 VFS readdir /         if n >= GLOB_MAX_MATCHES { break; }        // 超限截断,不是错误(与 bash 遇到过多匹配时的实用做法一致) /         if matches_prefix_suffix(entry.name(), &prefix_suffix) { /             out[n][..entry.name().len()].copy_from_slice(entry.name()); /             n += 1; /         } /     } /     n / }
~~~

### 7.3 代码示例
接入点在 dispatch 之前,对每个参数单独检查是否需要展开 —— 与别名、环境变量展开属于同一类"前置处理层",不侵入 dispatch 本身:

~~~
// main.rs,命令执行前的参数预处理(设计提案) / fn preprocess_args(parsed: &mut Parsed, cwd_handle: Handle) { /     let mut matches = [[0u8; 32]; GLOB_MAX_MATCHES]; /     for i in 0..parsed.args.count() { /         if let Some(arg) = parsed.args.get(i) { /             let n = expand_glob(arg, cwd_handle, &mut matches); /             if n > 0 { /* 用匹配结果替换该参数位,后续匹配项追加到 args 末尾 */ } /         } /     } / }
~~~

### 7.4 判据与变异

| 判据 | 变异负样本 |
|---|---|
| ls *.log 展开为当前目录下所有以 .log 结尾的文件名 | 故意把 * 当字面字符传给 ls,判据应检测到命令收到的参数是字面的 *.log 而非文件列表 |
| 不含 * 的参数不触发 readdir 调用(避免无谓系统调用) | 故意对所有参数都调用 readdir,判据应检测到额外的系统调用开销 |
| 匹配数超过 GLOB_MAX_MATCHES 时截断而非崩溃或越界 | 故意不检查上限,构造超量匹配场景,判据应检测到数组越界 |

工作量估计:1–1.5 人月(含 readdir 接入、匹配逻辑、参数替换流程改造)。
## 8 作业控制:后台执行与 jobs/fg/bg
这是本文档改动面最大的一项,原因不是设计复杂,而是它触及内核 syscall 层——没有进程句柄的登记与查询能力,shell 侧什么也做不了。
### 8.1 机制对比
bash 用 & 把命令放到后台,进程组与会话(session/pgid)机制支撑 jobs/fg/bg/Ctrl+Z 的语义;内核维护进程组关系,shell 只是查询者。
### 8.2 改动面评估:为何需要新 syscall
当前 cmd_run(执行外部程序)调用现有的 process_create/thread_create/process_start 流程,run 本身是阻塞等待子进程退出的 —— 没有"启动后不等待"的选项,也没有"查询一个之前启动的进程现在是否还活着"的接口。要支持后台执行,至少需要:
run 新增一个"不等待"模式,启动后立即返回 shell 主循环,而不是阻塞直到子进程 exit
shell 侧需要一张"后台进程表"记录已启动但未等待的进程句柄,这本身不需要新 syscall,是 shell 自己的状态
jobs 命令需要查询"这个句柄对应的进程是否还活着",如果内核现有的进程查询能力(ps 命令已经在用)覆盖这个需求,可以复用;如果不够,需要新增查询维度
fg 需要"把一个后台进程转回阻塞等待",这需要内核支持对已经在跑的进程句柄做等待操作,而不仅仅是创建时就决定等不等待
### 8.3 分步方案
按改动面从小到大分两步,第一步可独立交付验证,不等第二步:
第一步(P2a):只做"命令后面加 & 立即返回提示符,不等待退出",不做 jobs/fg/bg 查询与控制。这一步的价值是运维可以启动一个长任务后继续操作 shell,不需要新 syscall(复用现有创建流程,只是不在 shell 侧阻塞 wait)
第二步(P2b):jobs 列出后台任务及其状态、fg/bg 切换,这一步需要第 8.2 节讨论的查询与等待能力扩展,涉及新 syscall,需要先走 ADR 裁决
### 8.4 代码示例(仅第一步,不等待型后台执行)

~~~
// main.rs,cmd_run 的 & 后缀处理(设计提案,只做第一步) / fn cmd_run(c: &Ctx) -> bool { /     let background = c.p.rest.ends_with(b"&"); /     let spawn_result = spawn_external(c.p.args.get(0), &build_argv(c.p)); /     match spawn_result { /         Ok(pid) => { /             if background { /                 c.st.bg_table.record(pid);   // 只记句柄,不等待(shell 侧状态,无新 syscall) /                 con_write(c.h, msg(M_RUN_BG_STARTED)); /             } else { /                 wait_for_exit(pid);           // 既有阻塞等待路径 /             } /             c.st.last_status = 0; /         } /         Err(_) => { con_write(c.h, msg(M_RUN_ERR)); c.st.last_status = 1; } /     } /     true / }
~~~

### 8.5 判据与变异

| 判据 | 变异负样本 |
|---|---|
| run /BIN & 后立即回到提示符,不等待子进程退出 | 故意仍然阻塞等待,判据应检测到提示符延迟出现 |
| 后台进程在子进程退出后不残留僵尸状态(需要与现有 proc_reap 机制衔接) | 故意不清理已退出的后台进程记录,判据应检测到进程表无限增长 |

工作量估计:第一步(不等待后台执行)1–1.5 人月;第二步(jobs/fg/bg 完整控制)额外 2–3 人月,且依赖新 syscall 的 ADR 裁决,不在本文档范围内擅自拍板该裁决结果。
## 9 脚本能力:变量赋值与控制流
这一项容易被误判为"完全没有脚本能力",但实际现状是"已有顺序脚本执行,缺变量与条件/循环"——评估与方案都要基于这个更准确的起点。
### 9.1 现状与可扩展性
main.rs **813 行**起已有脚本模式:若进程启动时 StartupInfo 页带 argv,取第一条参数作为一行命令,按 ; 分隔成多段顺序执行,空段跳过（run_segments 定义在 :273，交互与脚本共用）。这是 sh -c 风格的最小子集,而不是零基础。**核对注**：脚本模式**已经能跑管道**（ADR-155，:827 起的注释说明）——原稿说"只能顺序执行固定命令"低估了现状 |本章要补的是两样东西:变量赋值(第 4 章环境变量表的直接复用)、条件分支(新增,改动面较大)。
### 9.2 最小子集设计
不做完整 shell 语法(不支持嵌套子 shell、不支持函数定义、不支持复杂测试表达式),只做够用的两种结构:
变量赋值:NAME=VALUE 这一形式的段,直接写入第 4 章的 EnvTable,不需要 export 关键字(与脚本内赋值通常不需要导出的习惯一致)
简单 if:if CMD; then CMD2; fi 风格,根据 CMD 的 last_status($? ,第 3 章)决定是否执行 CMD2 —— 不支持 else、不支持嵌套 if,只做最常见的"条件执行一条命令"场景
### 9.3 代码示例

~~~
// main.rs,脚本模式的 ; 分段循环改造(设计提案,基于现有 807 行起的实现) / for part in line.split(|&b| b == b';') { /     let seg = trim_ascii(part); /     if seg.is_empty() { continue; } /   /     if let Some((name, value)) = try_parse_assignment(seg) { /         st.env.set(name, value).ok();   // 新增:变量赋值段,不经过 dispatch /         continue; /     } /     if let Some((cond_cmd, then_cmd)) = try_parse_if(seg) { /         run_segments(console, si_va, cond_cmd, &mut st); /         if st.last_status == 0 {         // 新增:条件判断读取第3章的 last_status /             run_segments(console, si_va, then_cmd, &mut st); /         } /         continue; /     } /     // 既有逻辑:普通命令段走原有的 run_segments /     run_segments(console, si_va, seg, &mut st); / }
~~~

### 9.4 判据与变异

| 判据 | 变异负样本 |
|---|---|
| FOO=bar; echo $FOO 输出 bar(赋值段与变量展开第4章联动) | 故意不识别赋值段、当成普通命令传给 dispatch,判据应检测到 unknown command 提示 |
| if cat exists.txt; then echo ok; fi 在文件存在时输出 ok,不存在时不输出 | 故意不读 last_status 而是无条件执行 then 分支,判据应检测到文件不存在时仍输出 ok |
| ; 两侧的普通命令段(非赋值、非 if)行为与改造前逐字节一致(回归安全线) | 故意改动了普通命令段的处理路径,判据应检测到既有脚本行为发生变化 |

工作量估计:1.5–2 人月(含赋值段识别、if 语法解析、与第3/4章联动的判据)。不纳入 for/while 循环,这类场景建议用外部脚本语言(第 9 章范围外)覆盖。
## 10 Tab 补全
命令名补全成本低(纯内存查表,P0),路径补全依赖目录读取(P1,与第 7 章通配符共享 readdir 接入工作)。
### 10.1 命令名补全(低改动面)
registry.rs 有全部命令名的静态字节数组（CMD_LS、CMD_CAT 等），但它们是**私有 const**（不是 pub const）。**核对注**：原稿示例写 &registry::CMD_LS 会**编译不过**——要么改成 pub(crate)，要么在 registry.rs 里加一个 pub(crate) const ALL_COMMANDS。补全只需要:用户敲的部分前缀,与这些常量逐一做前缀匹配,匹配到唯一一个就补全,匹配到多个就列出候选 —— 全程只查常量表,不需要新 syscall:

~~~
// user/shell/src/complete.rs(新文件,设计提案) / /// 命令名静态表:直接引用 registry.rs 已有的 CMD_* 常量,不重复定义。 / // 方案 A：在 registry.rs 里导出 pub(crate) const ALL_COMMANDS: &[&[u8]]，
// 方案 B：把 CMD_* 改成 pub(crate)。二选一，&registry::CMD_LS 直接写编译不过。
const COMMAND_NAMES: &[&[u8]] = registry::ALL_COMMANDS; /   / /// 返回匹配 prefix 的命令名列表(最多 COMPLETE_MAX 个)。 / pub fn complete_command(prefix: &[u8], out: &mut [&[u8]; COMPLETE_MAX]) -> usize { /     let mut n = 0; /     for name in COMMAND_NAMES { /         if name.starts_with(prefix) && n < COMPLETE_MAX { out[n] = name; n += 1; } /     } /     n / }
~~~

### 10.2 路径补全(依赖 VFS)
与第 7 章通配符展开共享同一个底层能力(readdir),区别是通配符匹配 * 模式,补全匹配"用户已输入的前缀"。建议两者共用一个 readdir 封装函数,避免重复实现同一段逻辑。
### 10.3 代码示例:按键接入

~~~
// main.rs 读行循环,Tab 键处理(设计提案) / fn handle_tab(console: u64, line_buf: &mut [u8; LINE_MAX], line_len: &mut usize, cwd: Handle) { /     let (cmd_part, is_first_word) = split_last_word(line_buf, *line_len); /     let mut out: [&[u8]; COMPLETE_MAX] = [&[]; COMPLETE_MAX]; /     let n = if is_first_word { /         complete_command(cmd_part, &mut out)   // 第10.1节:查命令名表 /     } else { /         complete_path(cmd_part, cwd, &mut out)  // 第10.2节:查目录项,依赖VFS /     }; /     match n { /         1 => replace_last_word(line_buf, line_len, out[0]),   // 唯一匹配,直接补全 /         0 => {},                                                // 无匹配,不响应(不报错) /         _ => list_candidates(console, &out[..n]),              // 多个匹配,列出候选(类 bash 双击Tab) /     } / }
~~~

### 10.4 判据与变异

| 判据 | 变异负样本 |
|---|---|
| 敲 ec 后按 Tab 补全为 echo(唯一匹配时) | 故意不做唯一性判断、总是列候选,判据应检测到唯一匹配时也要求用户二次选择 |
| 敲 l 后按 Tab 列出 ls/lspci/lsdev 等候选(多个匹配时) | 故意只返回第一个匹配,判据应检测到候选列表不完整 |
| 无任何匹配时不报错、不改变输入行内容 | 故意在无匹配时清空输入行,判据应检测到用户已输入内容丢失 |

工作量估计:命令名补全 0.5 人月;路径补全 1 人月(含与第7章共享的 readdir 封装)。
## 11 里程碑与工作量汇总
### 11.1 工作量汇总表

| 分期 | WP | 工作量 | 依赖 |
|---|---|---|---|
| P0 | 退出码 $? | 0.5 人月 | 无 |
| P0 | 环境变量 | 1–1.5 人月 | 无 |
| P0 | 命令历史 | 1 人月 | 无 |
| P0 | 别名 | 0.5 人月 | 无 |
| P1 | 通配符展开 | 1–1.5 人月 | VFS readdir |
| P1 | Tab 补全 | 0.5(命令名)+1(路径)人月 | 命令名部分无依赖;路径部分依赖 VFS readdir,可与通配符共享实现 |
| P2 | 脚本控制流 | 1.5–2 人月 | 第3/4章(退出码、环境变量) |
| P2 | 作业控制(第一步) | 1–1.5 人月 | 无新 syscall |
| P2 | 作业控制(第二步) | 2–3 人月 | 新 syscall,需先走 ADR 裁决 |

P0 四项合计约 3–3.5 人月,P1 两项合计约 2.5–3 人月,P2 三项合计约 4.5–6.5 人月(含待裁决的作业控制第二步)。
### 11.2 推荐实施顺序
第一步:退出码 $?(改动最小,立刻为后续所有判据提供"成功/失败"的统一语义)
第二步:环境变量(PATH 风格的配置传递能力,解锁第 9 章脚本赋值的前提)
第三步:命令历史与别名并行(两者互不依赖,可由不同人同时推进)
第四步:通配符展开与 Tab 补全并行(共享 readdir 接入工作,放在一起评审更高效)
第五步:脚本控制流(依赖第一、二步已完成)
第六步(待裁决后再排期):作业控制 —— 先完成不需要新 syscall 的第一步,第二步等 ADR 裁决
## 附录
### A 术语表

| 术语 | 含义 |
|---|---|
| dispatch | registry.rs 中命令名到处理函数的分发入口,编译期展开的匹配链,非函数指针表 |
| glob | 通配符展开,如 *.log 匹配当前目录下所有以 .log 结尾的文件 |
| readline | GNU 提供的交互式行编辑库,bash 的历史/补全均基于它实现 |
| TOFU | Trust On First Use,与本方案的别名/环境变量设计无直接关系,仅见于服务器版文档 |
| P0/P1/P2 | 本文档的分期标注:P0=零 syscall 变更,P1=需 VFS 能力接入,P2=需新 syscall 或新机制 |

### B 参考文献
GNU Bash Reference Manual — 变量展开、作业控制、历史机制的标准参照
GNU Readline Library — 历史与补全的实现参照(本方案未直接移植,仅借鉴交互模型)
仓库 user/shell/src/registry.rs、parser.rs、main.rs、redir.rs — 本文档全部方案的现状依据
ADR-155(管道与脚本模式共用执行路径)、ADR-131(外部 ELF 启动)— 仓库 docs/adr/ 目录
《Aurora OS 服务器版完整化开发文档》— 内核与系统服务层面的姊妹文档,本文档是其用户态 shell 部分的专项补充


---

## 附:核对与修订记录(2026-12-05)

逐条核对对象:仓库 HEAD `52a4205` 的 `user/shell/src`(main.rs 890 行、registry.rs 2 557 行、
parser.rs 242 行、redir.rs 115 行、notify.rs)。行数口径 `wc -l`。

**已改正**

| 位置 | 原稿 | 实测 |
|---|---|---|
| §1.1 内置命令 | 约 35 条，含 `wc`、`route`、`neigh` | **正好 35 条**；`wc` **不存在**；`route`/`neigh` 是 `ip` 的子命令 |
| §1.1 重定向 | "尚在推进中" | **已接线**（`run_one_redirected` → `redir::strip`） |
| §1.1 脚本模式 | main.rs 807 行起 | **813 行**起（`rt::args_at`）；`run_segments` 在 273 |
| §1.1 行内中断 | main.rs 732 行起 | `ctrl_c` 在 **743**（732 是文档注释） |
| §9.1 脚本现状 | "只能顺序执行固定命令" | **已支持管道**（ADR-155 共用 `run_segments`） |
| §10.1 补全示例 | `&registry::CMD_LS` | `CMD_*` 是**私有 const**，直接引用**编译不过**；需先导出 |

**核对为正确**:§1.3 的静态重定位约束（`registry.rs` 模块头逐字有）、
"dispatch 返回 bool 而非成败语义"、"没有 history/alias/glob/complete 模块"
（`user/shell/src` 只有 main/notify/parser/redir/registry 五个文件）、
"parser 只认空格与双引号"、`LINE_MAX = 128`（`main.rs`）、`ARG_LEN = 32` / `ARG_MAX = 8`（`parser.rs`）、
`ShellState` 目前**只有** `cwd` 与 `cwd_len` 两个字段（所以 §3 的 `last_status` 确实是新增）。

**本机未验证**:P0/P1/P2 的任何一项都**没有实际编码**；`user/shell` 是 `no_std` 二进制，
它**没有宿主测试**，本机也没有 C 工具链（clang/gcc/make 全无，只有 CMake），所以本文档里
"工作量 X 人月"全是**估计**，不是读数。
