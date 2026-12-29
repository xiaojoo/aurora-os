# ADR-894：文件背 mmap 与可执行映射（S2.5c 前置，121 号）

状态：**已采纳**（2026-12-29 使用者逐项裁决 D1–D8 均 A；片 a 实施与实测见文末补记）
关联：ADR-893 §八（S2.5c 勘察结论）、ADR-409（只读文件 mmap 纯函数层）、ADR-177（64–71 匿名）、ADR-106 §3（旧号返回集合钉死）、ADR-067（惰性区间）、ADR-070（W^X／每进程 PML4）、ADR-116（执行帧封存）、ADR-074/075（14 号 X＋固定 VA）、ADR-178（容量基线）、ADR-886（签名覆盖闸）、ADR-893 D5（动态对象签名策略）。

## 一、现状事实（代码核实，2026-12-29）

1. **三缺口**（ADR-893 §八复核成立）：64 号 `sys_mmap` 对 bit1 拒 X（`kernel/src/sched/user.rs:682`，E_DENIED）、非 0 建议 VA 拒（`user.rs:687`，E_NOT_SUPPORTED）、无 fd/offset 参数；musl 端口 `port_mmap` 对 `fd!=-1`／`start!=0`／`PROT_EXEC` 回 ENOSYS（`tools/s5/port_musl.py:465`）。ld.so 须在用户态自映射 libc.so，三项缺一不可。
2. **14 号已有 X＋固定 VA 全链**：`sys_aspace_map` rsi bit1→USER_RX（`user.rs:2452`），r10 固定 VA 走页对齐／用户窗口／`reserve_va_at`／目标树查重／回滚（`user.rs:2484-2527`；ADR-074/075）。障碍不在 mm 层。
3. **W^X 在 PageFlags 构造期强制**：`PageFlags::new` 拒 W+X（`kernel/src/memory/mm.rs:206` WxViolation）；USER_RX 可用（`mm.rs:220`）。64 号拒 X 是 syscall 层策略，不是机制缺失。
4. **惰性表实际容量已是 4096 区间×64 页**（`mm.rs:3453-3454`；`user.rs:661` 注释"8 格/16 页"是过时漂移，ADR-352 点名过的同形）。填充硬编码 USER_RW（`mm.rs:3735`），取指故障明确不修（ADR-067 决策 3，`arch/x86_64/trap.rs:1134-1138`）。表全局单张、每格带 as_slot/task 归属；退出经 `lazy_release_task` 整批回收（`sched/mod.rs:900/1415`，ADR-730）。
5. **页缓存进不了 #PF**：24 槽扇区级 LRU，RANK_GROW=4 低于 VMM=20/PMM=30，未命中关中断忙轮询等盘（`filesystem/vfs_ro.rs:2560-2641`、`block_io.rs:246`）。故障内读盘违反 AGENTS 硬约束 6 → v1 走 **syscall 上下文预填**，按需填页另立项。
6. **libc.so 689KB≈173 页 > 64 页/区间**：单个 PT_LOAD 段可能超单区间容量，须分组或扩容。MAX_LAZY_PAGES=64 被 .bss 成本钉死（frames 逐格预分配；ADR-178 曾否决 4096 页版＝128MB .bss，见 capacity-baseline.toml reason）。
7. **先例一**：ADR-893 §一事实 7 裁决"文件背 mmap 不需要"——该结论适用范围是**内核装载路径**（rt read+copy 仍成立）；§八实测证明 ld.so 用户态自映射绕不开。本 ADR **限定**该事实的适用范围，不推翻内核装载路径。
8. **先例二**：ADR-409（提议）已落纯函数 `plan_ro_mmap`（`crates/host-svc-unit/src/lib.rs:1023`，head_skip/BeyondEof 语义宿主验透），syscall 层未实现且明写"不新增 syscall 号（要 AGENTS 授权）"。本 ADR 复用该纯函数层并扩展到 RW/X。
9. **号位**：113–119 预留 NOSYS（ADR-892），120=arch_prctl（ADR-893），下一可用 **121**。

## 二、裁决问题清单（D1–D8）

### D1 总体路线
**问**：文件背映射能力怎么给？
**选项**：A. **新号 121 SYS_MMAP_FILE**（handle/off/len/prot/addr），syscall 上下文 read+copy 预填，登记进惰性表（每区间权限＋组归属）；64/65/66/14 返回集合一个字不改（ADR-106 §3）。B. 扩 64 号 ABI（加寄存器）——旧号混入两套语义，违反返回集合钉死纪律。C. 用户态 glue（port 读缓冲＋匿名映射）——匿名 X 拆 W^X，ADR-893 §八已否。
**推荐 A**：14 号固定 VA 链与惰性表归属/回收管线全部可复用；新号旧号各走各的，每片独立过门禁。

### D2 W^X 策略
**问**：可执行映射怎么开？
**选项**：A. **文件背 RX 放行**（内容由内核从持权文件句柄 read+copy，X 帧经 ADR-116 封存）；匿名 X 仍拒；W+X 仍构造期拒；mprotect 不做 W→X。B. 连匿名 X 一起开——推翻 ADR-070，不推荐。
**推荐 A**：X 的安全理由是"内容来自文件而非刚写进去的字节"，文件背＋封存恰好保住这条理由。

### D3 MAP_FIXED 语义
**问**：非 0 addr 怎么办？
**选项**：A. **复用 14 号 r10 全链**（页对齐／用户窗口／reserve_va_at／目标树查重／回滚），冲突明确拒；Linux MAP_FIXED 的"静默替换"由 port 侧先 munmap 再 map 承担。B. 内核静默替换——要拆既有映射与资源袋语义，面大，v1 不做。
**推荐 A**：沿用 Aurora"要么原样拿到、要么明确拒绝"纪律（与 14 号同源）。

### D4 大文件容量
**问**：单段超 64 页（256KiB）怎么办？
**选项**：A. **内核透明分组**：整段 VA 一次保留，按 ≤64 页切连续子区间登记（表项加 group 字段），返回单一 base；munmap 按组整收，退出回收不变；不动容量常量、.bss 只增表项字段。B. port 侧拆分（内核零改）——mprotect/munmap 跨区间语义全压 port，清理侧漏风险。C. 扩 MAX_LAZY_PAGES 到 256——LazyRegion≈2KB×4096≈8MB .bss，镜像布局须重裁（ADR-178 已否过更大版）。
**推荐 A**。

### D5 mprotect 与 PROT_NONE
**问**：RELRO 与预留怎么满足？
**选项**：A. **v1 只做整段 W→R**（现成 lazy_protect）；port 把 RELRO 映成独立区间再 mprotect；musl 的 PROT_NONE 预留步骤由 port 跳过（MAP_FIXED＋reserve_va_at 已保无冲突）。B. 扩 partial mprotect＋X 方向——要区间拆分记录，mm 结构变更，v1 不做。
**推荐 A**：RELRO 本质是"映完关写"，整段 W→R 够用；多核 TLB shootdown 是惰性路径既有欠账（ld.so 在多线程前完成 RELRO，v1 不扩）。

### D6 权限与签名
**问**：fd 要什么权？签名闸怎么接？
**选项**：A. **RIGHT_READ 即可**（read+copy 语义，不新增权限位）；dynlink dev 档按 ADR-893 D5=A 对未签名动态对象按对象计数放行，签名档 fail-closed；多对象签名清单仍是 D5-B TODO（S2.5c 通过后重开，BACKLOG 已登记）。B. 要求 RIGHT_MAP——read+copy 不映射文件对象本身，语义不符。C. 先强制多对象签名——被格式级变更阻塞（ADR-886 余量 96B），S2.5c 动不了。
**推荐 A**。

### D7 特性档与分片
**问**：怎么隔离、怎么切？
**选项**：A. **新特性 `mmap-file`（默认关）**，两片：a＝内核 121 号＋惰性表扩展＋ktests＋变异；b＝port 动态 mmap/mprotect＋muslprobe 端到端＋宿主仪器＋零回归（验证档 `dynlink,mmap-file,aurorafs-rw`）。B. 并入 dynlink 档一片到底——跨内核/用户态/工具链三域，红起来定位成本高（ADR-893 D7 否 B 同因）。
**推荐 A**。

### D8 与 ADR-409 的关系
**问**：只读文件 mmap 提议怎么处理？
**选项**：A. **121 号复用并扩展 ADR-409 的 plan_ro_mmap 纯函数**（RW/X/offset 语义），ADR-409 的 syscall 层提议标记被本 ADR 取代，纯函数层保留出处。B. ADR-409 独立保留（只 RO）另立 RO 号——两个文件 mmap 号并存，能力面碎片化。
**推荐 A**。

## 三、推荐裁决下的契约骨架（裁决后细化）

**121 号 SYS_MMAP_FILE**（特性 `mmap-file`，默认关；号位表与 check-syscall-abi-arms 臂同步登记）：

| 寄存器 | 含义 | 形状闸 |
|---|---|---|
| rdi | 文件句柄（RIGHT_READ） | 坏句柄/缺权 → E_BAD_HANDLE/E_DENIED |
| rsi | 文件字节偏移 | 页对齐否则 E_INVALID；越 EOF → E_INVALID（复用 plan_ro_mmap BeyondEof） |
| rdx | 长度（字节） | 0/溢出 → E_INVALID；向上圆整到页 |
| r10 | prot：bit0=W、bit1=X | W+X → E_DENIED（PageFlags 构造兜底）；0=只读 |
| r8 | addr：0=内核发，非 0=固定 | 页对齐/用户窗口/保留表冲突 → E_INVALID/E_NOT_SUPPORTED（同 14 号） |

返回：映射基 VA（页对齐）；失败负错误码。MAP_PRIVATE 为隐含唯一语义（v1 无 MAP_SHARED）。

**内核流程**（syscall 上下文，故障路径不读盘）：权检→形状检→VA 获取（固定走 reserve_va_at，内核发走 alloc_user_va_range）→按 ≤64 页分组→逐区间：phys_alloc→**分块读文件**（复用 AuroraFS/FAT32 读路径，512B 栈缓冲，无堆分配）→HHDM 灌页→mm::map（按区间权限 RX/R/RW）→X 帧封存（ADR-116）→惰性表登记（prot/group，filled 全置）。读失败整组回滚（放 VA＋释帧），不留半映射。

**表项扩展**：LazyRegion 加 prot/group 两个 u16 字段；capacity-baseline cost 按实际结构体重登记。不新增 MAX_* 常量。

**生命周期**：munmap（65）按 VA 找组长整组回收；mprotect（66）整段 W→R（RELRO）；退出 lazy_release_task 不变。文件区间全预填，demand-zero 缺页不应发生；若发生取指故障即 bug，Kill 不变（ADR-067 决策 3 无需改）。

**端口侧**（tools/s5/port_musl.py 动态模式）：`__mmap` fd!=-1 → FD_LOOKUP＋121；MAP_FIXED 替换语义 → 先 munmap 再 121；PROT_NONE 预留 → 跳过；RELRO → 独立区间＋66；`__mprotect` PROT_EXEC → 仍拒（v1 无 W→X）。

**验证面**（D7 片 b）：ktests（内容逐字节对账／X 生效／固定冲突拒／W+X 拒／组 munmap／退出回收／RELRO）＋变异 M1 内容偏移错／M2 X 位丢失／M3 固定闸放开／M4 封存去掉，各证红后还原复绿＋端到端 DYN-MUSL-HELLO-OK＋MUSL-DYN-OK（verify_musl_dyn.py）＋宿主第二仪器（readelf 段对账、映射内容与文件字节比对）＋各档零回归。

## 四、明确不做（本片）

按需填页（#PF 内读盘、页缓存故障路径接线）、MAP_SHARED、匿名 X、W→X mprotect、partial mprotect、多核 TLB shootdown（惰性路径既有欠账）、dlopen、PIE 主程序（裸 ET_DYN 仍拒）、多对象签名清单（D5-B TODO）、113–119 预留号、Linux mmap 全 flag 面（MAP_ANONYMOUS 仍走 64 号）。

## 五、裁决记录（2026-12-29，使用者逐项裁决）

D1=A（新号 121 SYS_MMAP_FILE，64/65/66/14 返回集合不改）；D2=A（文件背 RX＋ADR-116 封存，匿名 X 仍拒）；
D3=A（复用 14 号 r10 固定 VA 链，冲突明确拒，替换语义由 port 承担）；D4=A（内核透明分组，不动容量常量）；
D5=A（整段 W→R，RELRO 独立区间，PROT_NONE 预留 port 跳过）；D6=A（RIGHT_READ，签名沿用 ADR-893 D5）；
D7=A（新档 mmap-file 默认关，两片 a/b）；D8=A（复用并取代 ADR-409 syscall 层提议，纯函数层保留出处）。

契约细化（裁决后）：121 号 rdi=u64::MAX 为匿名模式（清零填页，匿名 X 仍拒），供 ld.so 的 bss 尾段
与固定 VA 匿名映射使用；文件模式经 ReadTicket::reposition 票内私有游标定位 off，映射完 abort 弃票，
fd 位置不变（Linux mmap 语义）。66 号返回改动页数（既有契约），RELRO 断言按页数核。

## 六、片 a 实测补记（2026-12-29，WSL2 KVM /root/adr894-verify，基线 f0f3620b＝main）

1. 交付：121 号 SYS_MMAP_FILE（`mmap-file` 档默认关）——文件背 read+copy 预填（票内私有游标重定位，
   abort 弃票 fd 位置不变）、固定 VA 复用 14 号保留链（冲突明确拒）、文件背 RX＋frame_seal
   （帧号＝phys/PAGE，与 seal_exec_frames 同约定）、匿名模式清零、内核透明分组（≤64 页/区间，
   LazyRegion 增 prot/group，munmap 按组整收，退出 lazy_release_task 不变）；判据助手
   lazy_leaf_executable/lazy_frame_sealed；ktest 十格＋宿主 check_mmap_file＋判定表第 129 行＋logs 登记。
2. 验证：check **56/56**；组合档（dynlink,mmap-file,aurorafs-rw）t_mmap_file **十格全真**
   （ELF 69c9ed787369）；M1 偏移错→①②⑩红（越 EOF 拒）、M2 去 X 位→**仅②红**、M3 固定闸放开→**仅④红**、
   M4 去封存→**仅⑩红**，还原复绿十格全真；默认档 **PASS(33)** 零回归、dynlink,aurorafs-rw 档 **PASS(33)** 零回归。
3. 既有欠账暴露（非本片语义，归因闭合，未改 sched/timer 已实测语义）：
   ① mmap-file 单档 t_proc_kill HANG——BACKLOG 44297 已登记的 ADR-878 无超时回收循环欠账，本片链接序触发；
   ② 组合档 t_timer_ticks_recur recurring=false——三步隔离实验：main 基线同组合 PASS、本片树关 mmap-file 档 PASS、
   移除本片 ktest 仍红 ⇒ mmap-file 档代码布局触发的既有计时敏感用例抖动（BACKLOG 1872/3185 同类）。
   两项登记待专项，不在本片擅动。
4. 登记：unsafe +5（mm U2×3：填页视图/清零/可执行位遍历；muslprobe U5×2；total 718→723）；
   棘轮 sched→arch 583、capability 245、memory 280、storage 134；public_api +lazy_new_file_group/LazyFileErr/MAX_FILE_GROUP_PAGES；
   容量 +MAX_FILE_GROUP_PAGES=2048、MAX_FILE_GROUP_CHUNKS=32；号表 111 条；判定表 129 行；
   AUI 文档 syscall 总数 110→111；s5 source-manifest 与 syzkaller 号表重生。
5. 未验证：完整 129 行判定链留合并态重验；Miri/fuzz、真机、VMware 未跑。

## 七、片 b 基础设施与 S2.5c 端到端勘察（2026-12-29）

**交付（基础设施，各自正确性已验证）：**

1. **惰性子系统 AS-aware**：`lazy_new_file_group` 对带 AS 的调用方走 `aspace_map_slot`（frame_get 引用，与 14 号同律；phys_free refcnt 感知，2→1 只减不还），MAX（boot/内核）走原 `map()`；`lazy_release` 增 AS 分支（读叶子实际帧→清叶子→shootdown_masked→锁外 frame_put，AspaceMapping::Drop 同律）；`lazy_protect`/`lazy_leaf_writable`/`lazy_leaf_executable` 走区间所属 AS 的根（`lazy_root_of`）。**勘察发现：64/65/66/demand-zero 原只为内核 PML4 工作，从未在带 AS 的产品任务上被消费（S5 hello 经端口直写 stdio，不触堆）——文件背映射是第一个真实消费者，必须 AS-aware。**
2. **66 号 `mprotect_range` 兜底**：非惰性映射（rt 14 号铺的 VMO 段，ld.so RELRO 的目标）走 AS-aware 直接 PTE 修改；原 66 只认惰性表，RELRO 返回 -8 ⇒ musl 判失败 exit 127。
3. **port_musl 动态模式**：`__mmap`/`__munmap`/`__mprotect` 页粒度（内核只收整段操作；首回写 base 修复多页散映）；`__set_thread_area.s` 硬编码 Linux 158→120（汇编绕过 tag 翻译，原 → 未知号 -1 → `__init_tp` 失败 → musl `a_crash` hlt → 用户态 #GP）；`__syscall_cp` 汇编路径补 tag 翻译（`__aurora_nr_c` weak 全局函数复用 `__aurora_syscall_number`，保参调用）——原 cp 路径拿原始 tag 进 int 0x80 ⇒ write/read 全败、ld.so 错误消息写不出。
4. **MAX_VMOS 16→64**：libc.so 146 页按 ≤16 页分批建 11 个段 VMO，加 hello/栈/SI，16 格实测 -6。
5. **卷只存一份 libc.so**：hello_dyn 的 PT_INTERP 直指 `/lib/libc.so`（musl 的 ld.so 就是 libc.so 本身）；两份 689KB 超 ADR-887 的 1MiB 卷容量（AllocData 实测拒）。

**S2.5c 端到端阻塞（未达 DYN-MUSL-HELLO-OK，如实登记，不夸大）：**

- 真实 musl hello_dyn 经 ld.so 装载，`spawn_dyn` 峰值约 38 项资源（18 条 aspace_map＋14 VMO 句柄＋proc/job/栈/SI）> `MAX_OWNED=24` ⇒ -6。
- 直接抬 `MAX_OWNED=48` 撑爆 `sched/mod.rs:3421` `discard_asmaps` 按 MAX_OWNED 开的**栈数组**（#DF，AGENTS「栈数组不许跟容量走」纪律）；`adopt_asmaps` 同形。须先把这两处全容量临时栈袋改为**分批锁外 Drop**（或堆化/转移子进程袋），再抬容量——属 sched 语义变更，**另立子 ADR 裁决**，不在本片擅动。
- 已验证里程碑：121 文件背映射 `readback_ok=true`（AS-aware 生效）；子进程无 #GP/#PF 跑到 ld.so 晚期；RELRO mprotect 兜底生效；musl 错误消息通路修复。

## 八、补记（2026-12-29）：S2.5c 阻塞已由 ADR-899 解除并通过

- `MAX_OWNED=48`＋`OWNED_DRAIN_BIT` 分批锁外 Drop 已落地（ADR-899），真实 musl 动态端到端 `tools/verify_musl_dyn.py` 输出 `RC=0` / `verify_musl_dyn: PASS`，留档 `build/run-275518.log`：`DYN-MUSL-HELLO-OK`、`muslprobe: MUSL-DYN-OK`、`p2-pid1: 来源=AuroraFS盘根 pid=0 退出码=Some(0) ok=true`；`t_signal_roundtrip` 与 `t_aurorafs_exec_elf` 均通过，9 条失败全在既有白名单。动态 libc 的 scalar profile/`__syscall3` mprotect 归一化/musl 卷 BusyBox 落盘跳过等配套细节见 ADR-899 §三及 BACKLOG 本轮条目。
- 未验证仍为：完整 129 行判定链、Miri/fuzz、真机、VMware。

> AI生成