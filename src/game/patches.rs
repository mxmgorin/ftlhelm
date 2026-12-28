//! Patches of the engine's code: the widened pad test of its joystick scan, the touchscreen
//! query over all input devices, and the step cap of CFPS::OnLoop moved where the fast speed
//! can raise it.

use crate::sys::elf::le_u32;
use crate::sys::evdev::{BTN_DPAD_UP, BTN_SOUTH};
use crate::sys::patch::{JMP_LEN, jmp_code, patch, put_jmp, take_data, take_trampoline, unique_site};
use crate::sys::util::log;

/// CFPS::OnLoop caps the step with "movss cap(%rip),%xmm1; unpcklpd %xmm0,%xmm0" within
/// this many bytes of its start.
const STEP_CAP_SCAN: usize = 0x100;
const STEP_CAP_LOAD: [u8; 4] = [0xf3, 0x0f, 0x10, 0x0d];
const STEP_CAP_NEXT: [u8; 4] = [0x66, 0x0f, 0x14, 0xc0];

/// scan_joystick takes a device without ABS_X/ABS_Y only when it reports BTN_DPAD_UP,
/// tested as "testb $mask,keybits+BTN_DPAD_UP/8(%rax); je reject" within this many bytes.
const PAD_TEST_SCAN: usize = 0x200;
const TESTB_ABS: [u8; 2] = [0xf6, 0x80];
const JE_REL32: [u8; 2] = [0x0f, 0x84];
const TESTB_LEN: usize = 7;
const JE_LEN: usize = 6;
const JNZ_REL8: u8 = 0x75;
const JNZ_LEN: usize = 2;

/// sys_graphics_init looks for a touchscreen with "mov $XIAllMasterDevices,%esi;
/// mov display(%rip),%rdi; call *p_XIQueryDevice(%rip)" within this many bytes of its start.
const TOUCH_QUERY_SCAN: usize = 0x1400;
const MOV_ESI_IMM32: u8 = 0xbe;
const MOV_RDI_RIP: [u8; 3] = [0x48, 0x8b, 0x3d];
const CALL_RIP: [u8; 2] = [0xff, 0x15];
const XI_ALL_DEVICES: u32 = 0;
const XI_ALL_MASTER_DEVICES: u32 = 1;

fn bit_mask(code: u16) -> u8 {
    1 << (code % 8)
}

/// Makes scan_joystick also take a device reporting BTN_SOUTH, a pad with neither sticks
/// nor D-pad buttons; returns false with the reason logged when the test is not found.
/// # Safety
/// `scan` is the game's scan_joystick, which no thread runs yet.
pub unsafe fn accept_buttons_only_pads(scan: usize) -> bool {
    let site_len = TESTB_LEN + JE_LEN;
    let mask = bit_mask(BTN_DPAD_UP);
    // SAFETY: the scan stays within the start of scan_joystick's code.
    let code = unsafe { std::slice::from_raw_parts(scan as *const u8, PAD_TEST_SCAN) };
    let Some(site) = unique_site(code, site_len, "pad scan: test", |i| {
        code[i..i + TESTB_ABS.len()] == TESTB_ABS
            && code[i + TESTB_LEN - 1] == mask
            && code[i + TESTB_LEN..i + TESTB_LEN + JE_REL32.len()] == JE_REL32
    }) else {
        return false;
    };
    let at = scan + site;
    let dpad_disp = le_u32(code, site + TESTB_ABS.len()) as i32;
    let je_rel = le_u32(code, site + TESTB_LEN + JE_REL32.len()) as i32;
    let reject = (at as i64 + site_len as i64 + je_rel as i64) as usize;
    let Ok(south_disp) = i32::try_from(dpad_disp as i64 - i64::from(BTN_DPAD_UP / 8) + i64::from(BTN_SOUTH / 8)) else {
        log!("pad scan: key bitmap out of reach");
        return false;
    };

    // testb dpad; jnz accept; testb south; jnz accept; jmp reject; accept: jmp back.
    let tests_len = 2 * (TESTB_LEN + JNZ_LEN);
    let Some(t) = take_trampoline(at, tests_len + 2 * JMP_LEN, 1) else {
        log!("pad scan: no trampoline room within reach");
        return false;
    };
    let accept = t + tests_len + JMP_LEN;
    // SAFETY: t lies in the writable trampoline page with the whole sequence taken.
    unsafe {
        let mut p = t;
        for (disp, bit) in [(dpad_disp, mask), (south_disp, bit_mask(BTN_SOUTH))] {
            std::ptr::copy_nonoverlapping(TESTB_ABS.as_ptr(), p as *mut u8, TESTB_ABS.len());
            ((p + TESTB_ABS.len()) as *mut i32).write_unaligned(disp);
            ((p + TESTB_LEN - 1) as *mut u8).write(bit);
            p += TESTB_LEN;
            (p as *mut u8).write(JNZ_REL8);
            ((p + 1) as *mut u8).write((accept - (p + JNZ_LEN)) as u8);
            p += JNZ_LEN;
        }
        put_jmp(p, reject);
        put_jmp(accept, at + site_len);
    }
    // SAFETY: the test lies in scan_joystick's idle code.
    unsafe { patch("pad scan", at, &jmp_code(at, t, site_len)) }
}

/// Makes sys_graphics_init look for a touchscreen among all input devices: a master device
/// carries the classes of the device used last. `query` is its XIQueryDevice pointer's
/// address; returns false with the reason logged when the query is not found.
/// # Safety
/// `graphics_init` is the game's sys_graphics_init, which no thread runs yet.
pub unsafe fn query_all_touch_devices(graphics_init: usize, query: usize) -> bool {
    let imm_len = std::mem::size_of::<u32>();
    let (mov_esi_len, mov_rdi_len) = (1 + imm_len, MOV_RDI_RIP.len() + std::mem::size_of::<i32>());
    let call_at = mov_esi_len + mov_rdi_len;
    let site_len = call_at + CALL_RIP.len() + std::mem::size_of::<i32>();
    // SAFETY: the scan stays within sys_graphics_init's code and the function after it.
    let code = unsafe { std::slice::from_raw_parts(graphics_init as *const u8, TOUCH_QUERY_SCAN) };
    let Some(site) = unique_site(code, site_len, "touch scan: query", |i| {
        let call = i + call_at;
        let target = || (graphics_init + i + site_len) as i64 + le_u32(code, call + CALL_RIP.len()) as i32 as i64;
        code[i] == MOV_ESI_IMM32
            && le_u32(code, i + 1) == XI_ALL_MASTER_DEVICES
            && code[i + mov_esi_len..i + mov_esi_len + MOV_RDI_RIP.len()] == MOV_RDI_RIP
            && code[call..call + CALL_RIP.len()] == CALL_RIP
            && target() == query as i64
    }) else {
        return false;
    };
    // SAFETY: the immediate lies in sys_graphics_init's idle code.
    unsafe { patch("touch scan", graphics_init + site + 1, &XI_ALL_DEVICES.to_le_bytes()) }
}

/// CFPS::OnLoop's step cap, as the float of the data page its load reads.
#[derive(Clone, Copy, Debug)]
pub struct StepCap(usize);

impl StepCap {
    pub fn get(self) -> f32 {
        // SAFETY: the float redirect_step_cap placed in the data page, mapped for good.
        unsafe { (self.0 as *const f32).read() }
    }

    pub fn set(self, cap: f32) {
        // SAFETY: as for `get`; the data page stays writable.
        unsafe { (self.0 as *mut f32).write(cap) };
    }
}

/// Points CFPS::OnLoop's step cap load at a float of the data page, so the fast speed can
/// raise the cap; returns that float, or None with the reason logged.
/// # Safety
/// `fps_loop` is the game's CFPS::OnLoop, which no thread runs yet.
pub unsafe fn redirect_step_cap(fps_loop: usize) -> Option<StepCap> {
    let insn = STEP_CAP_LOAD.len() + std::mem::size_of::<i32>();
    // SAFETY: the scan stays within the start of CFPS::OnLoop's code.
    let code = unsafe { std::slice::from_raw_parts(fps_loop as *const u8, STEP_CAP_SCAN) };
    let site = unique_site(code, insn + STEP_CAP_NEXT.len(), "step cap: load", |i| {
        code[i..i + STEP_CAP_LOAD.len()] == STEP_CAP_LOAD
            && code[i + insn..i + insn + STEP_CAP_NEXT.len()] == STEP_CAP_NEXT
    })?;
    let disp_at = fps_loop + site + STEP_CAP_LOAD.len();
    let next = fps_loop + site + insn;
    // SAFETY: disp_at holds the rel32 of the load, inside the code read above.
    let disp = unsafe { (disp_at as *const i32).read_unaligned() };
    let cap = (next as i64 + disp as i64) as usize;
    let Some(redirected) = take_data(next, std::mem::size_of::<f32>(), std::mem::align_of::<f32>()) else {
        log!("step cap: no room near the code");
        return None;
    };
    // SAFETY: cap is the game's constant; redirected lies in the writable data page.
    unsafe { (redirected as *mut f32).write((cap as *const f32).read()) };
    let rel = (redirected as i64 - next as i64) as i32;
    // SAFETY: the displacement lies in CFPS::OnLoop's idle code.
    unsafe { patch("step cap", disp_at, &rel.to_le_bytes()) }.then_some(StepCap(redirected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_touchscreen_query_asks_for_all_devices() {
        // SAFETY: sysconf has no preconditions.
        let len = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let pages = TOUCH_QUERY_SCAN.div_ceil(len) + 1;
        // SAFETY: an anonymous private mapping touches nothing else.
        let page = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                pages * len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(page, libc::MAP_FAILED);
        let func = page as usize;
        let query = func + pages * len - std::mem::size_of::<usize>();
        let site = 0x40;
        let mut code = vec![MOV_ESI_IMM32];
        code.extend_from_slice(&XI_ALL_MASTER_DEVICES.to_le_bytes());
        code.extend_from_slice(&MOV_RDI_RIP);
        code.extend_from_slice(&0i32.to_le_bytes());
        code.extend_from_slice(&CALL_RIP);
        let next = func + site + code.len() + std::mem::size_of::<i32>();
        code.extend_from_slice(&((query - next) as i32).to_le_bytes());
        // SAFETY: the mapping is writable and holds the site.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (func + site) as *mut u8, code.len()) };
        // SAFETY: the mapping stands in for sys_graphics_init; no thread runs it.
        assert!(!unsafe { query_all_touch_devices(func, query + 1) }, "another pointer's call is no match");
        // SAFETY: as above.
        assert!(unsafe { query_all_touch_devices(func, query) });
        // SAFETY: the immediate lies in the mapping.
        assert_eq!(unsafe { ((func + site + 1) as *const u32).read_unaligned() }, XI_ALL_DEVICES);
        // SAFETY: as above.
        assert!(!unsafe { query_all_touch_devices(func, query) }, "patched once");
        // SAFETY: unmaps the mapping made above.
        unsafe { libc::munmap(page, pages * len) };
    }
}
