//! CPUID 特性检测（手册 §5.1）。
//!
//! 位号按 Intel SDM Vol.2A 的 CPUID 叶/位定义填写，**评审时逐项核对**；
//! 通用代码只依赖本结构，不依赖 CPU 型号。

#[derive(Debug, Clone, Copy, Default)]
pub struct CpuFeatures {
    pub nx: bool,
    pub smep: bool,
    pub smap: bool,
    pub pcid: bool,
    pub x2apic: bool,
    pub xsave: bool,
    pub rdrand: bool,
    pub tsc_inv: bool,
    pub hypervisor: bool,
    pub hypervisor_signature: [u8; 12],
    pub kvm: bool,
    pub kvm_clock: bool,
    pub kvm_clock_legacy: bool,
    pub kvm_clock2: bool,
    pub kvm_stable_bit: bool,
    /// SYSCALL/SYSRET（0x8000_0001 EDX bit11）。快路径是**可选特性**：缺失就不装 LSTAR，
    /// 由 `sys_abi_info()` 报 false，程序退回 `int 0x80`（不进 §5.1 的必需项清单）。
    pub syscall: bool,
    /// 页属性表（CPUID.1:EDX bit16）。它为真才允许用 IA32_PAT 的 PAT5=WC 映射显存。
    pub pat: bool,
}

const KVM_SIGNATURE: [u8; 12] = *b"KVMKVMKVM\0\0\0";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KvmClockFeatures {
    pub legacy: bool,
    pub clocksource2: bool,
    pub stable_bit: bool,
}

pub fn classify_kvm_clock(features_eax: u32) -> KvmClockFeatures {
    KvmClockFeatures {
        legacy: features_eax & (1 << 0) != 0,
        clocksource2: features_eax & (1 << 3) != 0,
        stable_bit: features_eax & (1 << 24) != 0,
    }
}

pub fn is_kvm_signature(signature: &[u8; 12]) -> bool {
    signature == &KVM_SIGNATURE
}

pub fn detect() -> CpuFeatures {
    // CPUID 在本工具链版本里是安全函数；无内存副作用，且不依赖任何未初始化状态。
    let l1 = core::arch::x86_64::__cpuid(1);
    let l7 = core::arch::x86_64::__cpuid_count(7, 0);
    let ext = core::arch::x86_64::__cpuid(0x8000_0001);
    // 0x8000_0007 的 EDX bit8 = invariant TSC
    let ext7 = core::arch::x86_64::__cpuid(0x8000_0007);
    let bit = |v: u32, i: u32| -> bool { v & (1 << i) != 0 };
    let hypervisor = bit(l1.ecx, 31);
    let (hv_ebx, hv_ecx, hv_edx) = if hypervisor {
        let hv = core::arch::x86_64::__cpuid(0x4000_0000);
        (hv.ebx, hv.ecx, hv.edx)
    } else {
        (0, 0, 0)
    };
    let mut hypervisor_signature = [0u8; 12];
    hypervisor_signature[0..4].copy_from_slice(&hv_ebx.to_le_bytes());
    hypervisor_signature[4..8].copy_from_slice(&hv_ecx.to_le_bytes());
    hypervisor_signature[8..12].copy_from_slice(&hv_edx.to_le_bytes());
    #[cfg(feature = "fault-cpuid-corrupt-signature")]
    {
        hypervisor_signature[0] ^= 1;
    }
    let kvm = is_kvm_signature(&hypervisor_signature);
    let kvm_features_eax = if kvm { core::arch::x86_64::__cpuid(0x4000_0001).eax } else { 0 };
    let clock = classify_kvm_clock(kvm_features_eax);

    CpuFeatures {
        nx: bit(ext.edx, 20),
        smep: bit(l7.ebx, 7),
        smap: bit(l7.ebx, 20),
        pcid: bit(l1.ecx, 17),
        x2apic: bit(l1.ecx, 21),
        xsave: bit(l1.ecx, 26),
        rdrand: bit(l1.ecx, 30),
        tsc_inv: bit(ext7.edx, 8),
        hypervisor,
        hypervisor_signature,
        kvm,
        kvm_clock: kvm && (clock.legacy || clock.clocksource2),
        kvm_clock_legacy: clock.legacy,
        kvm_clock2: clock.clocksource2,
        kvm_stable_bit: clock.stable_bit,
        syscall: bit(ext.edx, 11),
        pat: bit(l1.edx, 16),
    }
}

impl CpuFeatures {
    /// §5.1 的“必需（M4 起）”里 long mode/NX 这两条在本切片就要判：
    /// NX 缺失意味着页表执行位不可用，W^X 无从谈起。
    pub fn missing_required(&self) -> Option<&'static str> {
        if !self.nx {
            return Some("NX");
        }
        None
    }
}
