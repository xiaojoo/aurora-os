# ADR-892：mount/umount2 与动态挂载表（S2.2）——裁决问题清单

状态：已采纳并验证（2026-12-28 使用者逐项裁决 D1–D9；WSL KVM 实测补记见文末）
关联：ADR-114（静态挂载表与路径前缀命名空间，使用者已拍板）、ADR-886（S2.2 mount 授权设计输入）、ADR-883（统一块源视图与卷标识选根）、ADR-890/891（合成命名空间与 proc_dev 模块形状）、ADR-044（SCC/棘轮）、ADR-248/259（块层外层秩硬约束）、ADR-007/074（HANDLE 锁纪律）

## 一、背景与已裁决输入（不再重开）

- **现状**：`fs_open::MOUNTS` 是编译期静态表（五个 cfg 变体），`resolve()` 最长前缀匹配；`/`（FAT 根）、`/w`（fs-rw 可写）、`/aurora`（AuroraFS）、`/proc`、`/dev`（proc-dev 合成）全部写死。无运行期挂/卸能力。
- **ADR-114 已裁决**：路径前缀统一命名空间——动态挂载必须延续前缀模型，不另立命名空间机制。
- **ADR-886 已记入设计输入**：mount 权限**参考 Linux**——默认普通进程无挂载权，以 capability 特权挂载句柄授权为主，可叠加挂载点路径白名单以便用户自挂数据盘；**排除「永不开放 mount」的封闭模型**。
- **号段事实**：已用最大号 109（ftruncate）；100–103 信号、104–109 *at；哨兵 62/63（RESERVED）与 99（NOT_A_NUMBER）不动。**110/111 空闲**。
- **锁序事实**：rank 33 空闲（34=HANDLE_TABLE、35=HANDLE、36=NET、37=BLOCK、38=DENTRY）；AHCI 入口拒绝外层 rank≥4（ADR-248）⇒ 任何持锁探盘都非法，探盘必须在锁外。
- **安全事实**：exec_gate 签名覆盖闸（ADR-886）按路径经 fs_open 读盘验签——动态挂载不得绕过它。

## 二、裁决问题清单（D1–D9）

### D1 范围边界
**问**：S2.2 是否定为「mount(110) + umount2(111) + 动态挂载表 + 与静态 MOUNTS 共存解析」，**不含** switch_root/pivot_root（另片）、fstab 式持久化（用户态 init 职责）、/bin /etc /lib 目录树打包（S2.3/S2.4）？
**选项**：A. 按此边界（含 umount）；B. 连 switch_root 一起做；C. 只做 mount 不做 umount。
**推荐 A**：umount 必须有（否则挂载只增不减，回收与 busy 语义无法验证）；switch_root 涉及根切换与 PID1 重 exec，影响面大，另片裁决。

### D2 号段与登记
**问**：mount=110、umount2=111（109 之后连续两号）？
**选项**：A. 110/111；B. 预留 110–119 挂载族（pivot_root 等未来续号）。
**推荐 A**：两号够用，未来续号再登记。新号须同步：dispatch 臂（含 nosys 门控）、`gen_syzkaller_numbers.py` 重生成、本 ADR 的 ABI 契约表、check-syscall-abi-arms 对账。

### D3 授权模型（核心）
**问**：挂载权怎么授？
**选项**：A. **挂载能力句柄**——新 `ObjRef::Mount { scope }`，boot 授给 PID1/init，普通进程默认无（拒 -4）；可经 90/91 号转移并收窄路径白名单（委托留 S2.2b）；B. cred 位（Linux CAP_SYS_ADMIN 同形，sys_mount 查 current_cred）；C. 句柄为主 + cred 兜底。
**推荐 A**：与 ADR-886 已记方向一致（capability 句柄授权为主）；句柄可审计、可转移、可收窄，比全局 cred 位更贴本仓能力模型。slice 1 只做 boot→init 一次授权，不做委托。

### D4 挂载源命名
**问**：mount 的 source 参数用什么标识一块卷？
**选项**：A. **卷标识字符串**（`PARTUUID=…`/`UUID=…`，与 ADR-883 root= 同语法同解析器）；B. 块设备能力句柄（需先发明 device handle 对象，目前无）；C. 裸端口号。
**推荐 A**：复用 ADR-883 统一块源视图，零新对象类型；C 是「写死口号」后门口径，排除。

### D5 挂载点与遮蔽规则
**问**：target 路径的约束？
**选项**：A. **须为现有目录**（stat 校验，Linux 同形）；禁止遮蔽 `/`、`/proc`、`/dev` 等内核合成/根挂载；静态 `/w`、`/aurora` 允许被同名动态挂载遮蔽否？同路径重复挂载拒；B. 任意路径前缀均可挂（不要求目录存在）。
**推荐 A**，且静态 `/w`、`/aurora` **也禁止遮蔽**（产品语义稳定）；动态挂载点只允许在根卷已存在目录下。最长前缀优先（ADR-114 不变）。重复挂载回 -21（E_EXISTS）。

### D6 fstype 与 flags
**问**：fstype 显式还是自动探测？flags 最小集？动态 AuroraFS 挂载可写否？
**选项**：A. **fstype 显式（"fat32"/"aurorafs"）+ 卷魔数校验双重**（不符拒挂）；flags 仅 RDONLY（1）；aurorafs 动态挂载在 aurorafs-rw 档允许写（RDONLY 强制只读）；B. 自动探测魔数；C. flags 含 NOEXEC/NOSUID 等全套。
**推荐 A**：显式+校验双保险（探测会把坏卷猜成别的类型）；NOEXEC 等留后续（exec_gate 已管验签，NOEXEC 语义另裁决）。

### D7 挂载表并发与锁序（唯一新锁）
**问**：动态表用什么并发方案？busy 判定怎么做？
**选项**：A. **新 IrqSpinLock rank 33**（叶子临界区：resolve 只读抄出表项即放锁；sys_mount 的探盘/魔数校验/target stat 全在锁外）；busy 用**每挂载原子开计数**（grant 时增、close 时减，umount 锁内只读原子 ⇒ 不嵌套 HANDLE）；B. umount 扫句柄表判 busy（需 33→35 嵌套登记）；C. 无锁快照发布（Once 式 COW，每次挂载重建整表）。
**推荐 A**：rank 33 空闲且所有临界区叶子，不新增任何嵌套关系；原子计数把 busy 判定降为读原子。按硬约束 4 四件齐全：lock-order.md 登记、代码 rank、重入负样本、反序负样本。C 的 COW 重建在 16 槽下可行但发布/回收语义更绕，slice 1 不取。

### D8 生命周期
**问**：挂载持久化否？进程退出自动卸否？umount2 flags？
**选项**：A. **仅运行期**（重启丢失）；不自动卸（init 负责回收）；umount2 flags=0，有开句柄回 -16（E_BUSY 语义，本仓用 E_AGAIN 还是新码须定）；MNT_FORCE 留后续；B. 持久化到根卷（fstab 式）；C. 进程退出自动卸其挂载。
**推荐 A**：Linux 同形（内核挂载运行期、fstab 是用户态）；busy 拒卸错误码建议复用 -16 E_AGAIN（「稍后再试」语义已存在，不新造码）。

### D9 容量与安全交互
**问**：动态表容量？挂载计 Job 额度否？验签交互？
**选项**：A. **16 槽定长静态表**（与静态 MOUNTS 合并 resolve）；满表回 -6（E_EXHAUSTED）；挂载表本身不计 Job 页额度（定长静态、无堆）；动态卷上 ELF 执行仍走 exec_gate 签名覆盖闸，挂载不 bypass 验签；B. 8 槽；C. 动态扩容（堆）。
**推荐 A**：16 槽够 slice 1（静态 5 + 动态 16）；C 违反零堆纪律且引入分配失败路径。

## 三、推荐裁决下的契约骨架（裁决后细化）

| 号 | 名 | 参数 | 返回 | 关键错误 |
|---|---|---|---|---|
| 110 | SYS_MOUNT | rdi=source 串 ptr, rsi=source len, rdx=target ptr, r10=target len, r8=fstype ptr/len 打包, r9=flags | 0 成功 | -4 无权/-2 路径或源不存在/-15 fstype 不符或 flags 非法/-21 重复挂载/-6 满表/-7 探盘失败 |
| 111 | SYS_UMOUNT2 | rdi=target ptr, rsi=len, rdx=flags(=0) | 0 成功 | -4 无权/-2 未挂载/-16 有开句柄 |

- 挂载能力句柄：`ObjRef::Mount { scope: u8 }`（slice 1 scope=全局，白名单收窄留 S2.2b）；boot 在 PID1 启动前 grant；sys_mount/umount2 先 resolve 句柄验 RIGHT_MOUNT（新权限位）再操作。
- 动态表项：`{ prefix: [u8; 32], source_id: 卷标识快照, backend, writable, open_count: AtomicU32, gen }`；resolve 静态+动态合并最长前缀。
- 门控：新特性 `mount`（implies fs-open），默认关（ADR-298 先例）；毕业另裁决。
- 模块边：动态表放 `filesystem/fs_open`（storage 内，零新模块边）；Mount 句柄在 capability（capability→storage 既有边，**注意棘轮按短名累加**，新引用尽量用文件内已导入短名）；boot 授权在 integration。
- 验证：ktest 新用例（正向挂/读/写/卸 + 负样本：无权、坏 fstype、遮蔽、重复、busy、满表）+ 宿主卷指纹第二仪器 + 变异 ≥3 + 零回归（默认/fs-open/aurorafs-rw/proc-dev）+ 判定表新行。

## 四、前置与分支策略

- **建议先合并 ADR-890/891 两片**（feat/adr-890-proc-dev → feat/adr-891-proc-processes）并在合并态重跑完整 127 行判定链，再开 feat/adr-892-mount——避免三层叠加。若使用者选择直接叠加，本片基线为 0dcef6f7。
- 新锁 rank 33 须按硬约束 4 四件齐全；新号须过 check-syscall-abi-arms 与 syzkaller 号表同步。
- 本片不触发 SCC 变更（storage/capability/integration 既有边内操作）；若实施中发现需新模块边，停下来另裁决。

## 五、明确不做（本片）

switch_root/pivot_root；fstab 持久化；mount 委托与路径白名单收窄（S2.2b）；NOEXEC/NOSUID 等 flags；MNT_FORCE；/bin /etc /lib 目录树打包（S2.3/S2.4）；动态链接（S2.5）；真机/VMware。

## 六、裁决记录（2026-12-28，使用者逐项裁决）

- **D1＝A＋switch_root**：mount + umount2 + 动态挂载表，**且 switch_root 纳入本片**（根重绑 + put_old 旧根安置；不自动 exec，调用方经 16 号自行重 exec）。fstab 持久化、目录树打包仍另片。
- **D2＝B**：预留 **110–119 挂载族**。本片用 **mount=110、umount2=111、switch_root=112**；113–119 登记为预留（dispatch 回 nosys，未来 pivot_root 等续号）。
- **D3＝A**：挂载能力句柄 `ObjRef::Mount { scope }`，新权限位 `RIGHT_MOUNT`；boot 授 init；普通进程无权拒 -4；委托收窄留 S2.2b。
- **D4＝A**：source 为卷标识字符串（PARTUUID=/UUID=，复用 ADR-883 解析器）。
- **D5＝A**：target 须现有目录；禁遮蔽 `/`、`/proc`、`/dev`、`/w`、`/aurora`（switch_root 的根重绑是显式特权例外，不走普通 mount）；重复挂载 -21。
- **D6＝A**：fstype 显式 + 魔数双重校验；flags 仅 RDONLY=1；aurorafs-rw 档动态 AuroraFS 可写。
- **D7＝A**：新 `IrqSpinLock` **RANK_MOUNT_TABLE=33**，全叶子临界区；探盘/魔数校验/target stat 全在锁外；busy 用每挂载开计数。**计数协议**（实施细化）：open 成功后 `mount_open_inc(port,part,mgen)` 在挂载锁内校验动态项 gen+Active 才增（失败则关句柄回 -16）；close/dup/revoke/release_proc_table 在 HANDLE 锁**外**增减（33 与 35 从不嵌套，顺序取锁）；umount 持挂载锁读 opens==0 才删（inc 与 umount 同锁串行化，无竞态窗口）。
- **D8＝A**：仅运行期；不自动卸；busy 回 -16（E_AGAIN）；MNT_FORCE 留后续。
- **D9＝A**：16 槽定长静态表；满表 -6；零堆；动态卷 ELF 仍走 exec_gate 验签。

### 6.1 switch_root(112) 契约（D1 扩展）

- 参数：rdi=new_root ptr, rsi=len, rdx=put_old ptr, r10=len, **r8=挂载能力句柄**。
- **实施细化（mount/umount2 同）**：fstype 不用字符串而用 **tag**（1=fat32, 2=aurorafs），
  与 flags 打包进 r9（`flags | tag<<8`）——六寄存器装得下 source/target 双 ptr+len + 句柄。
  mount：rdi=source ptr, rsi=source len, rdx=target ptr, r10=target len, r8=句柄, r9=打包；
  umount2：rdi=target ptr, rsi=len, rdx=flags(=0), r8=句柄。
- new_root 须为一个**动态挂载点**的根路径；put_old 须为 new_root 卷上**现有目录**。
- 语义（持挂载锁一次完成）：在 put_old 建动态项指向**旧根**卷（port/part）；置根覆盖项（prefix="/"、root_override）指向 new_root 卷。既有句柄持 port/part 不受影响（Linux 同形）；此后路径解析的 "/" 走新根。
- 不自动 exec；调用方（init）自行经 16 号从新根重 exec。失败 fail-closed，不改表。
- 错误：-4 无权/-2 路径非挂载点或 put_old 非目录/-15 参数非法/-6 满表。

### 6.2 实施细化：resolve 重构与 mgen

- `resolve()` 改回 owned Copy 快照 `ResolvedMount { prefix_len, port, part, writable, backend, mgen }`（静态项 mgen=0；动态项 mgen=entry.gen）；动态最长前缀优先，root_override 胜静态 "/"。
- `OpenedNode::{File,Dir,AuroraFile,AuroraDir}` 增 `mgen: u32`（旧 `Opened` 不变——exec 路径不授句柄、不计数）。
- 计数钩子五处：user.rs open 成功（inc 带 mgen 校验）、handle::close（dec）、handle::dup（inc plain）、revoke_task 与 release_proc_table（锁内收集 (port,part)、锁外 dec）。transfer 不改计数。
- 环内棘轮：capability→storage 与 sched→storage 新增引用站点按 ADR-766 先例登记增长（实施后实测数填登记）。

## 七、实测补记（2026-12-28，WSL2 KVM `/root/adr890-verify`，基线 `0dcef6f7`＝ADR-891 分支）

1. **编译与静态门禁**：`do_check` **56/56（rc=0）**。零新增 unsafe（Once/IrqSpinLock 用既有原语）；新锁 `RANK_MOUNT_TABLE=33` 按硬约束 4 四件齐全（lock-order.md 登记、代码 rank、`mount_lock_reentry_guard` 判据、变异档重入升 L4 留证）。SCC 两环原样（新边 storage→sync/driver 既有、capability/sched→storage 既有）。棘轮登记增长（ADR-766 先例）：capability→storage 44→56、sched→arch 553→562、sched→capability 236→240、sched→storage 116→128、storage→driver 63→65、storage→sync 14→16。`mount,aurorafs-rw` 档编译通过（Aurora 动态挂载臂）。
2. **QEMU 正向（KVM，mount,fs-rw）**：**PASS(33)**，ktests **221/221**，清洁重建内核 ELF sha256 `3aafdb4fa946c94ecd98de0fc0493e5a4e3c9e4a5c0b38295453b72d58aac8af`（短 `3aafdb4fa946`）。`t_mount_ns` 十格全真（auth/mnt/read/busy/dup/ro/switch/back/guard/dupmnt）；witness 行 `mount: ok target=/PROJECT`、`umount: ok`、`switch_root: ok new_root=/PROJECT put_old=/PROJECT/PROJECT` 真实到达串口；宿主 `check_mount_ns` **bad=[]**。
3. **变异证红**（均从 Windows 原始字节还原）：M1 umount 跳过 busy 闸 → busy/dup 红 **FAIL(35)**；M2 open 计数不增 → busy/dup 红 **FAIL(35)**；M3 保护前缀闸放开 → auth 红 **FAIL(35)**。还原后复跑 **PASS(33)** 十格全真。
4. **零回归**：默认 **PASS(33) 118/118**；fs-open **PASS(33) 211/211**；aurorafs-rw **PASS(33) 222/222**；proc-dev **PASS(33) 212/212**。
5. **实施中发现与修复**：① dup 的 VfsFile 共享游标**早返分支**不经过尾部计数钩子——在早返处锁外补 inc_vol（33 与 35 从不嵌套）；② close/revoke 的 dec 钩子与 open 的 inc 钩子在批量编辑中曾被静默漏写，逐个补齐并以 o1 计数诊断定位；③ `open_node_product` 的 synth 分支漏改 `synth_parts` 新签名（仅 proc-dev 档编译，mount,fs-rw 不暴露）；④ switch_root 后根覆盖项占同卷，同卷再挂正确拒 -21——重复挂载判据须在根重绑前跑；⑤ 测试拓扑只有一块可挂卷，满表 -6 负样本未被 ktest 覆盖（记入 KNOWN-LIMITATIONS §4.4）。
6. **既有欠账（本片发现，未顺手改）**：`fs-rw + aurorafs-rw` 组合同时激活两个 MOUNTS cfg 变体（E0428），HEAD 上已存在；测试档分开避开。
7. **构建确定性注**：增量构建跨会话偶发产物哈希漂移（pos 2c3fc12aeb72 / restore eb22ec9efe5b）；清洁重建（cargo clean -p aurora-kernel）两次产物 sha256 均为 `3aafdb4fa946c94ecd98de0fc0493e5a4e3c9e4a5c0b38295453b72d58aac8af`，确定性证实，以此为 canonical。
8. **字节对账**：17 个改动文件 Windows/WSL sha256 完全一致。
9. **未做 / 未验证**：委托收窄（S2.2b）、MNT_FORCE、fstab、113–119 预留号、NOEXEC 等 flags；完整 128 行判定链留合并态重验（890/891/892 三片叠加）；Miri/fuzz、真机、VMware 未跑。AOCI：mm.rs 未变动第 10 条未触发，MCP 工具不在本会话工具表。

> AI生成
