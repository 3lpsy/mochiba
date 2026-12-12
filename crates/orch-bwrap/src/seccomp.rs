//! Pure-Rust host-endian Linux BPF seccomp filter generator for `bwrap --seccomp <fd>`.

/// Build a compiled classic BPF (`sock_filter` array) seccomp program for Linux `x86_64`/`aarch64`.
/// Returns `None` on unsupported platforms or architectures so callers never pass invalid bytecode.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) fn build_seccomp_bpf() -> Option<Vec<u8>> {
    const BPF_LD: u16 = 0x00;
    const BPF_W: u16 = 0x00;
    const BPF_ABS: u16 = 0x20;
    const BPF_JMP: u16 = 0x05;
    const BPF_JEQ: u16 = 0x10;
    const BPF_K: u16 = 0x00;
    const BPF_RET: u16 = 0x06;

    const OFFSET_NR: u32 = 0;
    const OFFSET_ARCH: u32 = 4;

    #[cfg(target_arch = "x86_64")]
    const EXPECTED_ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const EXPECTED_ARCH: u32 = 0xc000_00b7;

    const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
    // SECCOMP_RET_ERRNO (0x0005_0000) | EPERM (1)
    const SECCOMP_RET_EPERM: u32 = 0x0005_0001;

    let blocked = blocked_syscalls();
    let mut program: Vec<SockFilter> = Vec::with_capacity(blocked.len() + 5);

    // Load seccomp_data.arch and reject any foreign ABI (e.g. 32-bit compat on x86_64).
    program.push(SockFilter::new(BPF_LD | BPF_W | BPF_ABS, 0, 0, OFFSET_ARCH));
    program.push(SockFilter::new(
        BPF_JMP | BPF_JEQ | BPF_K,
        1,
        0,
        EXPECTED_ARCH,
    ));
    program.push(SockFilter::new(BPF_RET | BPF_K, 0, 0, SECCOMP_RET_EPERM));

    // Load seccomp_data.nr and check against the blocked syscall table.
    program.push(SockFilter::new(BPF_LD | BPF_W | BPF_ABS, 0, 0, OFFSET_NR));
    let total = blocked.len();
    for (idx, &nr) in blocked.iter().enumerate() {
        let jump_to_deny = u8::try_from(total - idx).ok()?;
        program.push(SockFilter::new(
            BPF_JMP | BPF_JEQ | BPF_K,
            jump_to_deny,
            0,
            nr,
        ));
    }

    program.push(SockFilter::new(BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW));
    program.push(SockFilter::new(BPF_RET | BPF_K, 0, 0, SECCOMP_RET_EPERM));

    let mut bytes = Vec::with_capacity(program.len() * 8);
    for inst in program {
        inst.write_native_bytes(&mut bytes);
    }
    Some(bytes)
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
pub(crate) fn build_seccomp_bpf() -> Option<Vec<u8>> {
    None
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[derive(Debug, Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
impl SockFilter {
    const fn new(code: u16, jt: u8, jf: u8, k: u32) -> Self {
        Self { code, jt, jf, k }
    }

    fn write_native_bytes(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.code.to_ne_bytes());
        out.push(self.jt);
        out.push(self.jf);
        out.extend_from_slice(&self.k.to_ne_bytes());
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn blocked_syscalls() -> Vec<u32> {
    let raw: &[libc::c_long] = &[
        libc::SYS_ptrace,
        libc::SYS_kexec_load,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_bpf,
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_perf_event_open,
        libc::SYS_open_by_handle_at,
        libc::SYS_unshare,
    ];
    raw.iter()
        .filter_map(|&nr| u32::try_from(nr).ok())
        .collect()
}
