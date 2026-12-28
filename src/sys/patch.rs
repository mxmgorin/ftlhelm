//! Code patches within rel32 reach of the executable: PLT slot redirection, inline hooks
//! through a trampoline page, byte patches of the game's code, and a data page its code reads.

use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::util::log;

const MAPS: &str = "/proc/self/maps";

/// Pages mapped within rel32 reach of the game's code: where the first is tried, its size,
/// and the spacing of the addresses tried around the code.
const NEAR_PAGE_HINT: usize = 0x7000_0000;
const NEAR_PAGE: usize = 4096;
const NEAR_PAGE_STEP: usize = 0x100_0000;
const JMP_REL32: u8 = 0xe9;
pub const JMP_LEN: usize = 1 + std::mem::size_of::<i32>();
/// "mov $imm64,%rax" and "jmp *%rax".
const MOVABS_RAX: [u8; 2] = [0x48, 0xb8];
const JMP_RAX: [u8; 2] = [0xff, 0xe0];
const FAR_JMP_LEN: usize = MOVABS_RAX.len() + std::mem::size_of::<u64>() + JMP_RAX.len();
const NOP: u8 = 0x90;

/// The trampoline page and how much of it is taken, as addresses.
static TRAMPOLINES: Mutex<(usize, usize)> = Mutex::new((0, 0));
/// The page of data the game's code reads and the layer writes, the same way: apart from the
/// trampolines, as box64 drops the translated code of a page that is written to.
static DATA: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// Points the PLT slot at `slot` to `to`; returns the address it held, or None when the
/// slot cannot be made writable.
/// # Safety
/// `slot` is a PLT slot of the executable.
pub unsafe fn redirect_slot(slot: usize, to: usize) -> Option<usize> {
    if !protect(slot, std::mem::size_of::<usize>(), libc::PROT_READ | libc::PROT_WRITE) {
        return None;
    }
    // SAFETY: slot is a pointer-aligned PLT entry of the executable, writable now.
    Some(unsafe { (slot as *mut usize).replace(to) })
}

/// Reads the address the PLT slot at `slot` holds.
/// # Safety
/// `slot` is a PLT slot of the executable.
pub unsafe fn slot_target(slot: usize) -> usize {
    // SAFETY: slot is a PLT entry of the executable, mapped for the process's life.
    unsafe { (slot as *const usize).read() }
}

/// Whether addr lies in an executable mapping of this process; a preload also lands in
/// the launcher's processes.
pub fn mapped_executable(addr: usize) -> bool {
    mapping_of(addr).is_some_and(|m| m.exec)
}

/// One mapping of this process's address space.
pub struct Mapping {
    pub range: Range<usize>,
    pub exec: bool,
}

/// The mapping that holds `addr`; None when no mapping does.
pub fn mapping_of(addr: usize) -> Option<Mapping> {
    let maps = std::fs::read_to_string(MAPS).ok()?;
    maps.lines().filter_map(parse_mapping).find(|m| m.range.contains(&addr))
}

/// Reads one line of the maps file.
fn parse_mapping(line: &str) -> Option<Mapping> {
    let mut parts = line.split_whitespace();
    let (lo, hi) = parts.next()?.split_once('-')?;
    let perms = parts.next()?;
    let range = usize::from_str_radix(lo, 16).ok()?..usize::from_str_radix(hi, 16).ok()?;
    Some(Mapping { range, exec: perms.as_bytes().get(2) == Some(&b'x') })
}

fn protect(at: usize, len: usize, prot: libc::c_int) -> bool {
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let start = at & !(page - 1);
    let end = (at + len + page - 1) & !(page - 1);
    // SAFETY: the range covers mapped code of this process.
    unsafe { libc::mprotect(start as *mut libc::c_void, end - start, prot) == 0 }
}

fn fits_rel32(from: usize, to: usize) -> bool {
    let d = to as i64 - from as i64;
    d >= i32::MIN as i64 && d <= i32::MAX as i64
}

/// Writes `parts` back to back at `at`.
/// # Safety
/// `at` must be writable for the parts' total length.
unsafe fn put_code(at: usize, parts: &[&[u8]]) {
    let mut p = at as *mut u8;
    for part in parts {
        // SAFETY: the caller keeps `at` writable for the parts' total length.
        unsafe {
            std::ptr::copy_nonoverlapping(part.as_ptr(), p, part.len());
            p = p.add(part.len());
        }
    }
}

/// "jmp rel32" from `at` to `to`, padded with nops to `len` bytes; `to` within rel32 reach.
pub fn jmp_code(at: usize, to: usize, len: usize) -> Vec<u8> {
    let rel = (to as i64 - (at + JMP_LEN) as i64) as i32;
    let mut code = vec![JMP_REL32];
    code.extend_from_slice(&rel.to_le_bytes());
    code.resize(len.max(JMP_LEN), NOP);
    code
}

/// Writes "jmp rel32" at `at`.
/// # Safety
/// `at` must be writable for JMP_LEN bytes, with `to` within rel32 reach.
pub unsafe fn put_jmp(at: usize, to: usize) {
    // SAFETY: the caller keeps `at` writable for JMP_LEN bytes.
    unsafe { put_code(at, &[&jmp_code(at, to, JMP_LEN)]) };
}

/// The one offset in `code` where a `site_len` byte site passes `matches`; None with the
/// reason logged under `what` when there is none or more than one.
pub fn unique_site(code: &[u8], site_len: usize, what: &str, matches: impl Fn(usize) -> bool) -> Option<usize> {
    let mut sites = (0..=code.len().saturating_sub(site_len)).filter(|&i| matches(i));
    let Some(site) = sites.next() else {
        log!("{what} not found");
        return None;
    };
    if sites.next().is_some() {
        log!("{what} not unique");
        return None;
    }
    Some(site)
}

/// Writes `bytes` over the game's code at `at`, its pages writable for the write only;
/// false with the reason logged under `name` when they cannot be made writable.
/// # Safety
/// `at` starts `bytes.len()` bytes of the game's code that no thread runs yet.
pub unsafe fn patch(name: &str, at: usize, bytes: &[u8]) -> bool {
    if !protect(at, bytes.len(), libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) {
        log!("{name}: code not writable");
        return false;
    }
    // SAFETY: the bytes were just made writable; the caller keeps their code idle.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len()) };
    protect(at, bytes.len(), libc::PROT_READ | libc::PROT_EXEC);
    true
}

/// Writes "mov $to,%rax; jmp *%rax" at `at`.
/// # Safety
/// `at` must be writable for FAR_JMP_LEN bytes.
unsafe fn put_far_jmp(at: usize, to: usize) {
    // SAFETY: the caller keeps `at` writable for FAR_JMP_LEN bytes.
    unsafe { put_code(at, &[&MOVABS_RAX, &(to as u64).to_le_bytes(), &JMP_RAX]) };
}

fn map_near_page(at: usize, flags: libc::c_int, prot: libc::c_int) -> Option<usize> {
    // SAFETY: an anonymous private mapping touches nothing else.
    let page = unsafe {
        libc::mmap(at as *mut libc::c_void, NEAR_PAGE, prot, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | flags, -1, 0)
    };
    (page != libc::MAP_FAILED).then_some(page as usize)
}

fn unmap(page: usize) {
    // SAFETY: page is a mapping made by map_near_page.
    unsafe { libc::munmap(page as *mut libc::c_void, NEAR_PAGE) };
}

/// Maps a page with `prot` within a rel32 reach of `near`: at the hint, else at the first
/// free step around it.
fn place_near_page(near: usize, prot: libc::c_int) -> Option<usize> {
    if let Some(page) = map_near_page(NEAR_PAGE_HINT, 0, prot) {
        if fits_rel32(near, page) {
            return Some(page);
        }
        unmap(page);
    }
    let base = near & !(NEAR_PAGE_STEP - 1);
    let mut d = NEAR_PAGE_STEP;
    while d < i32::MAX as usize / 2 {
        for candidate in [base.checked_add(d), base.checked_sub(d)].into_iter().flatten() {
            // Kernels without MAP_FIXED_NOREPLACE take the address as a hint.
            if let Some(page) = map_near_page(candidate, libc::MAP_FIXED_NOREPLACE, prot) {
                if fits_rel32(near, page) {
                    return Some(page);
                }
                unmap(page);
            }
        }
        d += NEAR_PAGE_STEP;
    }
    None
}

/// Takes `len` bytes of the near page in `slot`, aligned to `align`, within rel32 reach of
/// `near`; maps the page with `prot` on first use.
fn take_near(slot: &Mutex<(usize, usize)>, prot: libc::c_int, near: usize, len: usize, align: usize) -> Option<usize> {
    let mut t = slot.lock().unwrap_or_else(|e| e.into_inner());
    if t.0 == 0 {
        t.0 = place_near_page(near, prot)?;
    }
    let at = (t.1 + align - 1) & !(align - 1);
    if at + len > NEAR_PAGE || !fits_rel32(near, t.0 + at) {
        return None;
    }
    t.1 = at + len;
    Some(t.0 + at)
}

/// Takes `len` bytes of the trampoline page, aligned to `align`, within rel32 reach of
/// `near`.
pub fn take_trampoline(near: usize, len: usize, align: usize) -> Option<usize> {
    take_near(&TRAMPOLINES, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC, near, len, align)
}

/// Takes `len` bytes of the data page, aligned to `align`, within rel32 reach of `near`.
pub fn take_data(near: usize, len: usize, align: usize) -> Option<usize> {
    take_near(&DATA, libc::PROT_READ | libc::PROT_WRITE, near, len, align)
}

/// The entry that runs a hooked function's original code, as a function pointer of type F;
/// empty until its hook is placed.
pub struct Orig<F> {
    entry: AtomicUsize,
    function: PhantomData<F>,
}

/// Where `hook` keeps the entry of an Orig, of whatever type.
#[derive(Clone, Copy)]
pub struct OrigSlot(&'static AtomicUsize);

impl<F: Copy> Orig<F> {
    pub const fn new() -> Orig<F> {
        const { assert!(size_of::<F>() == size_of::<usize>(), "an Orig holds a function pointer") };
        Orig { entry: AtomicUsize::new(0), function: PhantomData }
    }

    /// `repl` unchanged: a replacement must have the original's type.
    pub const fn typed_repl(&self, repl: F) -> F {
        repl
    }

    pub const fn slot(&'static self) -> OrigSlot {
        OrigSlot(&self.entry)
    }

    /// The original's entry, as F.
    /// # Safety
    /// The hook is placed: `hook` has filled the slot.
    pub unsafe fn get(&self) -> F {
        let addr = self.entry.load(Ordering::Relaxed);
        // SAFETY: `hook` stored the entry of a function of type F, as the caller guarantees.
        unsafe { std::mem::transmute_copy::<usize, F>(&addr) }
    }
}

/// Diverts the function at `func` to `repl` after checking its first bytes, keeping an entry
/// that runs the original in `orig`; false with the reason logged under `name`. The prologue
/// must be whole instructions with no relative operands.
/// # Safety
/// `func` is a function no thread runs yet, of the type of `orig` and of `repl`.
pub unsafe fn hook(name: &str, func: usize, repl: usize, prologue: &[u8], orig: Option<OrigSlot>) -> bool {
    // SAFETY: func is a function the caller names; reading its prologue is in bounds.
    let current = unsafe { std::slice::from_raw_parts(func as *const u8, prologue.len()) };
    if prologue.len() < JMP_LEN || current != prologue {
        log!("{name}: prologue differs");
        return false;
    }
    let Some(entry) = take_trampoline(func, FAR_JMP_LEN + prologue.len() + JMP_LEN, 1) else {
        log!("{name}: no trampoline room within reach");
        return false;
    };
    let original = entry + FAR_JMP_LEN;
    // SAFETY: the entry lies in the writable trampoline page and reaches func's body.
    unsafe {
        put_far_jmp(entry, repl);
        std::ptr::copy_nonoverlapping(prologue.as_ptr(), original as *mut u8, prologue.len());
        put_jmp(original + prologue.len(), func + prologue.len());
    }
    if let Some(OrigSlot(slot)) = orig {
        slot.store(original, Ordering::Relaxed);
    }
    // SAFETY: the caller's function, idle, holds the prologue just matched.
    unsafe { patch(name, func, &jmp_code(func, entry, prologue.len())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOV_EAX_IMM32: u8 = 0xb8;
    const RET: u8 = 0xc3;
    const ORIGINAL_RESULT: i32 = 42;
    const REPLACEMENT_RESULT: i32 = 7;
    /// The mov: one whole instruction with no relative operand.
    const PROLOGUE_LEN: usize = 1 + std::mem::size_of::<i32>();

    extern "C" fn replacement() -> i32 {
        REPLACEMENT_RESULT
    }

    fn call(addr: usize) -> i32 {
        // SAFETY: addr holds code of an extern "C" fn() -> i32.
        unsafe { std::mem::transmute::<usize, extern "C" fn() -> i32>(addr)() }
    }

    #[test]
    fn data_near_the_code_is_writable_aligned_and_in_reach() {
        // SAFETY: sysconf has no preconditions.
        let len = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        let code = map_near_page(0, 0, libc::PROT_READ).expect("a page for the code");
        let a = take_data(code, 1, 1).expect("room near the code");
        let b = take_data(code, std::mem::size_of::<f32>(), std::mem::align_of::<f32>()).expect("room for more");
        assert!(b > a && b.is_multiple_of(std::mem::align_of::<f32>()) && fits_rel32(code, b));
        // SAFETY: b lies in the data page, writable for a float.
        unsafe { (b as *mut f32).write(1.5) };
        // SAFETY: as above.
        assert_eq!(unsafe { (b as *const f32).read() }, 1.5);
        assert_ne!(b / len, code / len);
        unmap(code);
    }

    #[test]
    fn a_hook_runs_the_replacement_and_its_entry_runs_the_original() {
        static ORIG: Orig<unsafe extern "C" fn() -> i32> = Orig::new();
        let mut code = vec![MOV_EAX_IMM32];
        code.extend_from_slice(&ORIGINAL_RESULT.to_le_bytes());
        code.push(RET);
        // SAFETY: sysconf has no preconditions.
        let len = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        // SAFETY: an anonymous private mapping touches nothing else.
        let page = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(page, libc::MAP_FAILED);
        let func = page as usize;
        // SAFETY: the page is writable and longer than the code.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len()) };
        assert!(protect(func, code.len(), libc::PROT_READ | libc::PROT_EXEC));
        assert_eq!(call(func), ORIGINAL_RESULT);
        let repl = ORIG.typed_repl(replacement) as *const () as usize;
        // SAFETY: func holds an extern "C" fn() -> i32 no other thread runs.
        let placed = unsafe { hook("test", func, repl, &code[..PROLOGUE_LEN], Some(ORIG.slot())) };
        assert!(placed, "the prologue matches");
        assert_eq!(call(func), REPLACEMENT_RESULT);
        // SAFETY: the hook is placed.
        assert_eq!(unsafe { ORIG.get()() }, ORIGINAL_RESULT);
        // SAFETY: as above.
        assert!(!unsafe { hook("test", func, repl, &code[..PROLOGUE_LEN], None) });
    }
}
