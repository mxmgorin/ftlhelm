//! The executable's ELF, read once from the file: its section table, the addresses of named
//! symbols, the PLT slots of imported functions, and the GNU build ID.

use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;

const EXE_ENV: &str = "FTLHELM_EXE";
const EXE_FALLBACK: &str = "/proc/self/exe";
const SHT_SYMTAB: u32 = 2;
const SHT_RELA: u32 = 4;
const SHT_NOTE: u32 = 7;
const SHT_DYNSYM: u32 = 11;
const EHDR_SHOFF: u64 = 0x28;
const EHDR_SHENTSIZE: u64 = 0x3a;
const EHDR_SHNUM: u64 = 0x3c;
const SHDR_SIZE: usize = 64;
const SH_TYPE: usize = 4;
const SH_OFFSET: usize = 24;
const SH_SIZE: usize = 32;
const SH_LINK: usize = 40;
const SYM_SIZE: usize = 24;
const ST_NAME: usize = 0;
const ST_VALUE: usize = 8;
const RELA_SIZE: usize = 24;
const R_OFFSET: usize = 0;
const R_INFO: usize = 8;
/// r_info holds the relocation type below this bit and the symbol index from it up.
const R_SYM_SHIFT: u32 = 32;
const R_X86_64_JUMP_SLOT: u32 = 7;
const NOTE_NAMESZ: usize = 0;
const NOTE_DESCSZ: usize = 4;
const NOTE_TYPE: usize = 8;
const NOTE_HDR_SIZE: usize = NOTE_TYPE + std::mem::size_of::<u32>();
const NOTE_ALIGN: usize = 4;
const NT_GNU_BUILD_ID: u32 = 3;
const NOTE_OWNER_GNU: &[u8] = b"GNU\0";

fn read_u16(f: &File, at: u64) -> Option<u16> {
    let mut b = [0u8; 2];
    f.read_exact_at(&mut b, at).ok()?;
    Some(u16::from_le_bytes(b))
}

fn read_u64(f: &File, at: u64) -> Option<u64> {
    let mut b = [0u8; 8];
    f.read_exact_at(&mut b, at).ok()?;
    Some(u64::from_le_bytes(b))
}

/// Reads `len` bytes at `at`; None when they run past the end of the file.
fn read_vec(f: &File, at: u64, len: usize) -> Option<Vec<u8>> {
    if at.checked_add(len as u64)? > f.metadata().ok()?.len() {
        return None;
    }
    let mut v = vec![0u8; len];
    f.read_exact_at(&mut v, at).ok()?;
    Some(v)
}

pub fn le_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("slice of four bytes"))
}

fn le_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("slice of eight bytes"))
}

/// An ELF file with its section header table, read once for every lookup.
pub struct Exe {
    file: File,
    sections: Sections,
}

impl Exe {
    /// The executable FTLHELM_EXE names, else this process's own; None when it cannot be read.
    pub fn open() -> Option<Exe> {
        let path = std::env::var(EXE_ENV).unwrap_or_else(|_| EXE_FALLBACK.to_string());
        Exe::read(File::open(path).ok()?)
    }

    fn read(file: File) -> Option<Exe> {
        let sections = Sections::read(&file)?;
        Some(Exe { file, sections })
    }

    /// Looks up the wanted symbols in .symtab; returns their addresses in order, 0 for each
    /// one missing.
    pub fn symbols(&self, wanted: &[&str]) -> Vec<usize> {
        let mut found = vec![0usize; wanted.len()];
        self.scan_symtab(wanted, &mut found);
        found
    }

    /// The GNU build ID; None when there is none.
    pub fn build_id(&self) -> Option<Vec<u8>> {
        self.sections.of_kind(SHT_NOTE).find_map(|s| find_build_id(&s.data(&self.file)?))
    }

    fn scan_symtab(&self, wanted: &[&str], found: &mut [usize]) -> Option<()> {
        let index: HashMap<&[u8], usize> = wanted.iter().enumerate().map(|(i, n)| (n.as_bytes(), i)).collect();
        let (f, sections) = (&self.file, &self.sections);
        for symtab in sections.of_kind(SHT_SYMTAB) {
            let Some(strtab) = sections.get(symtab.link()) else {
                continue;
            };
            let names = strtab.data(f)?;
            let syms = symtab.data(f)?;
            for sym in syms.as_chunks::<SYM_SIZE>().0 {
                let value = le_u64(sym, ST_VALUE) as usize;
                if value == 0 {
                    continue;
                }
                let Some(name) = table_str(&names, le_u32(sym, ST_NAME) as usize) else {
                    continue;
                };
                if let Some(&w) = index.get(name)
                    && found[w] == 0
                {
                    found[w] = value;
                }
            }
        }
        Some(())
    }

    /// Finds the PLT slot through which the file calls the library function `name`; returns
    /// the slot's address.
    pub fn plt_slot(&self, name: &str) -> Option<usize> {
        let (f, sections) = (&self.file, &self.sections);
        for rela_table in sections.of_kind(SHT_RELA) {
            let Some(dynsym) = sections.get(rela_table.link()).filter(|s| s.kind() == SHT_DYNSYM) else {
                continue;
            };
            let Some(strtab) = sections.get(dynsym.link()) else {
                continue;
            };
            let names = strtab.data(f)?;
            let syms = dynsym.data(f)?;
            let relas = rela_table.data(f)?;
            for rela in relas.as_chunks::<RELA_SIZE>().0 {
                let info = le_u64(rela, R_INFO);
                if info as u32 != R_X86_64_JUMP_SLOT {
                    continue;
                }
                let sym_at = (info >> R_SYM_SHIFT) as usize * SYM_SIZE;
                let Some(sym) = syms.get(sym_at..sym_at + SYM_SIZE) else {
                    continue;
                };
                if table_str(&names, le_u32(sym, ST_NAME) as usize) == Some(name.as_bytes()) {
                    return Some(le_u64(rela, R_OFFSET) as usize);
                }
            }
        }
        None
    }
}

/// An ELF file's section header table.
struct Sections(Vec<u8>);

/// One entry of the section header table.
#[derive(Clone, Copy)]
struct Section<'a>(&'a [u8]);

impl Sections {
    fn read(f: &File) -> Option<Sections> {
        let shoff = read_u64(f, EHDR_SHOFF)?;
        if read_u16(f, EHDR_SHENTSIZE)? as usize != SHDR_SIZE {
            return None;
        }
        let shnum = read_u16(f, EHDR_SHNUM)? as usize;
        read_vec(f, shoff, shnum * SHDR_SIZE).map(Sections)
    }

    /// Section `i`; None past the table.
    fn get(&self, i: usize) -> Option<Section<'_>> {
        self.0.get(i * SHDR_SIZE..(i + 1) * SHDR_SIZE).map(Section)
    }

    fn of_kind(&self, kind: u32) -> impl Iterator<Item = Section<'_>> {
        self.0.as_chunks::<SHDR_SIZE>().0.iter().map(|s| Section(&s[..])).filter(move |s| s.kind() == kind)
    }
}

impl Section<'_> {
    fn kind(self) -> u32 {
        le_u32(self.0, SH_TYPE)
    }

    /// The index of the section this one links to.
    fn link(self) -> usize {
        le_u32(self.0, SH_LINK) as usize
    }

    /// Reads the section's contents; None when they run past the end of the file.
    fn data(self, f: &File) -> Option<Vec<u8>> {
        read_vec(f, le_u64(self.0, SH_OFFSET), le_u64(self.0, SH_SIZE) as usize)
    }
}

/// The string at `at` of a string table, up to its terminator; None past the table.
fn table_str(table: &[u8], at: usize) -> Option<&[u8]> {
    table.get(at..)?.split(|&c| c == 0).next()
}

/// Walks a note section; returns the descriptor of its GNU build ID note.
fn find_build_id(notes: &[u8]) -> Option<Vec<u8>> {
    let align = |n: usize| n.next_multiple_of(NOTE_ALIGN);
    let mut at = 0;
    while at + NOTE_HDR_SIZE <= notes.len() {
        let namesz = le_u32(notes, at + NOTE_NAMESZ) as usize;
        let descsz = le_u32(notes, at + NOTE_DESCSZ) as usize;
        let kind = le_u32(notes, at + NOTE_TYPE);
        let name_at = at + NOTE_HDR_SIZE;
        let desc_at = name_at + align(namesz);
        let end = desc_at + align(descsz);
        if desc_at + descsz > notes.len() {
            return None;
        }
        if kind == NT_GNU_BUILD_ID && &notes[name_at..name_at + namesz] == NOTE_OWNER_GNU {
            return Some(notes[desc_at..desc_at + descsz].to_vec());
        }
        at = end;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::patch::slot_target;
    use std::io::Write;
    use std::os::fd::FromRawFd;

    // ELF64 values the reader itself never needs.
    const EHDR_SIZE: usize = 64;
    const SHT_STRTAB: u32 = 3;
    const R_X86_64_GLOB_DAT: u32 = 6;
    const NT_GNU_ABI_TAG: u32 = 1;
    const BUILD_ID_LEN: usize = 20;

    fn put(buf: &mut [u8], at: usize, bytes: &[u8]) {
        buf[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// An in-memory file holding `bytes`.
    fn memfile(bytes: &[u8]) -> File {
        // SAFETY: memfd_create with a NUL-terminated name.
        let fd = unsafe { libc::memfd_create(c"ftlhelm-test".as_ptr(), 0) };
        assert!(fd >= 0, "memfd_create failed");
        // SAFETY: a fresh descriptor the File now owns.
        let mut f = unsafe { File::from_raw_fd(fd) };
        f.write_all(bytes).expect("a memfd takes writes");
        f
    }

    /// An ELF image built section by section: the data after the header, the section
    /// headers last, a null section first.
    struct Elf {
        data: Vec<u8>,
        headers: Vec<[u8; SHDR_SIZE]>,
    }

    impl Elf {
        fn new() -> Elf {
            Elf { data: vec![0; EHDR_SIZE], headers: vec![[0; SHDR_SIZE]] }
        }

        /// Adds a section; returns its index.
        fn section(&mut self, kind: u32, link: usize, bytes: &[u8]) -> usize {
            let mut h = [0u8; SHDR_SIZE];
            put(&mut h, SH_TYPE, &kind.to_le_bytes());
            put(&mut h, SH_OFFSET, &(self.data.len() as u64).to_le_bytes());
            put(&mut h, SH_SIZE, &(bytes.len() as u64).to_le_bytes());
            put(&mut h, SH_LINK, &(link as u32).to_le_bytes());
            self.data.extend_from_slice(bytes);
            self.headers.push(h);
            self.headers.len() - 1
        }

        fn file(mut self) -> File {
            let shoff = self.data.len() as u64;
            put(&mut self.data, EHDR_SHOFF as usize, &shoff.to_le_bytes());
            put(&mut self.data, EHDR_SHENTSIZE as usize, &(SHDR_SIZE as u16).to_le_bytes());
            put(&mut self.data, EHDR_SHNUM as usize, &(self.headers.len() as u16).to_le_bytes());
            for h in &self.headers {
                self.data.extend_from_slice(h);
            }
            memfile(&self.data)
        }
    }

    /// A string table of `names`; returns it with each name's offset.
    fn strtab(names: &[&str]) -> (Vec<u8>, Vec<u32>) {
        let mut table = vec![0u8];
        let offsets = names
            .iter()
            .map(|n| {
                let at = table.len() as u32;
                table.extend_from_slice(n.as_bytes());
                table.push(0);
                at
            })
            .collect();
        (table, offsets)
    }

    fn symbols(entries: &[(u32, u64)]) -> Vec<u8> {
        let mut table = vec![0u8; SYM_SIZE];
        for &(name, value) in entries {
            let mut sym = [0u8; SYM_SIZE];
            put(&mut sym, ST_NAME, &name.to_le_bytes());
            put(&mut sym, ST_VALUE, &value.to_le_bytes());
            table.extend_from_slice(&sym);
        }
        table
    }

    fn relas(entries: &[(u64, u32, u32)]) -> Vec<u8> {
        let mut table = Vec::new();
        for &(offset, sym, kind) in entries {
            let mut rela = [0u8; RELA_SIZE];
            put(&mut rela, R_OFFSET, &offset.to_le_bytes());
            put(&mut rela, R_INFO, &(((sym as u64) << R_SYM_SHIFT) | kind as u64).to_le_bytes());
            table.extend_from_slice(&rela);
        }
        table
    }

    fn note(owner: &[u8], kind: u32, desc: &[u8]) -> Vec<u8> {
        let mut n = Vec::new();
        n.extend_from_slice(&(owner.len() as u32).to_le_bytes());
        n.extend_from_slice(&(desc.len() as u32).to_le_bytes());
        n.extend_from_slice(&kind.to_le_bytes());
        for part in [owner, desc] {
            n.extend_from_slice(part);
            n.resize(n.len().next_multiple_of(NOTE_ALIGN), 0);
        }
        n
    }

    #[test]
    fn the_symbol_table_gives_each_wanted_symbol_its_first_address() {
        let (names, at) = strtab(&["wanted_a", "other", "wanted_b"]);
        let mut elf = Elf::new();
        let strings = elf.section(SHT_STRTAB, 0, &names);
        let past_strings = names.len() as u32;
        let syms = symbols(&[(at[0], 0x1000), (at[1], 0x2000), (at[2], 0), (at[0], 0x3000), (past_strings, 0x4000)]);
        elf.section(SHT_SYMTAB, strings + 99, &syms);
        elf.section(SHT_SYMTAB, strings, &syms);
        let exe = Exe::read(elf.file()).expect("a section table");
        assert_eq!(exe.symbols(&["wanted_a", "wanted_b", "missing"]), [0x1000, 0, 0]);
    }

    #[test]
    fn a_plt_slot_is_the_jump_slot_of_the_named_symbol() {
        let (names, at) = strtab(&["snd_pcm_open", "snd_pcm_recover"]);
        let mut elf = Elf::new();
        let strings = elf.section(SHT_STRTAB, 0, &names);
        let symtab = elf.section(SHT_SYMTAB, strings, &symbols(&[(at[0], 0)]));
        elf.section(SHT_RELA, symtab, &relas(&[(0x6000, 1, R_X86_64_JUMP_SLOT)]));
        let dynsym = elf.section(SHT_DYNSYM, strings, &symbols(&[(at[0], 0), (at[1], 0)]));
        let relocs = relas(&[
            (0x5000, 2, R_X86_64_JUMP_SLOT),
            (0x5008, 1, R_X86_64_GLOB_DAT),
            (0x5010, 1, R_X86_64_JUMP_SLOT),
            (0x5018, 9, R_X86_64_JUMP_SLOT),
        ]);
        elf.section(SHT_RELA, dynsym, &relocs);
        let exe = Exe::read(elf.file()).expect("a section table");
        assert_eq!(exe.plt_slot("snd_pcm_recover"), Some(0x5000));
        assert_eq!(exe.plt_slot("snd_pcm_open"), Some(0x5010));
        assert_eq!(exe.plt_slot("snd_pcm_close"), None);
    }

    #[test]
    fn the_build_id_is_the_gnu_build_id_note() {
        let id = [0xab; BUILD_ID_LEN];
        let mut notes = note(b"XYZ\0", NT_GNU_BUILD_ID, &[1, 2, 3]);
        notes.extend(note(NOTE_OWNER_GNU, NT_GNU_ABI_TAG, &[0; 16]));
        notes.extend(note(NOTE_OWNER_GNU, NT_GNU_BUILD_ID, &id));
        let mut elf = Elf::new();
        elf.section(SHT_NOTE, 0, &notes);
        let build_id = |elf: Elf| Exe::read(elf.file()).expect("a section table").build_id();
        assert_eq!(build_id(elf), Some(id.to_vec()));
        let mut cut = note(NOTE_OWNER_GNU, NT_GNU_BUILD_ID, &id);
        cut.truncate(cut.len() - 1);
        let mut elf = Elf::new();
        elf.section(SHT_NOTE, 0, &cut);
        assert_eq!(build_id(elf), None);
        assert_eq!(build_id(Elf::new()), None);
    }

    #[unsafe(no_mangle)]
    extern "C" fn ftlhelm_test_marker_a() -> i32 {
        1
    }

    #[unsafe(no_mangle)]
    extern "C" fn ftlhelm_test_marker_b() -> i32 {
        2
    }

    /// This test binary as read for lookups.
    fn this_binary() -> Exe {
        Exe::read(File::open(EXE_FALLBACK).expect("the test binary is readable")).expect("a section table")
    }

    /// The markers' link-time addresses in this binary's .symtab, and their runtime ones.
    fn markers(exe: &Exe) -> ([usize; 2], [usize; 2]) {
        let found = exe.symbols(&["ftlhelm_test_marker_a", "ftlhelm_test_marker_b"]);
        assert!(found.iter().all(|&a| a != 0), "markers missing from .symtab: {found:x?}");
        (
            [found[0], found[1]],
            [ftlhelm_test_marker_a as *const () as usize, ftlhelm_test_marker_b as *const () as usize],
        )
    }

    #[test]
    fn this_binary_resolves_its_own_symbols_at_one_load_bias() {
        let (linked, runtime) = markers(&this_binary());
        assert_eq!(runtime[0].wrapping_sub(linked[0]), runtime[1].wrapping_sub(linked[1]));
    }

    /// Library functions a Rust test binary calls through its PLT.
    const PLT_CALLEES: [&std::ffi::CStr; 3] = [c"_Unwind_Resume", c"memcpy", c"memset"];

    #[test]
    fn this_binarys_plt_slots_hold_what_the_loader_bound() {
        let exe = this_binary();
        let (linked, runtime) = markers(&exe);
        let bias = runtime[0].wrapping_sub(linked[0]);
        let mut checked = 0;
        for name in PLT_CALLEES {
            let Some(slot) = exe.plt_slot(name.to_str().expect("an ASCII name")) else {
                continue;
            };
            // SAFETY: dlsym with a NUL-terminated name.
            let bound = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) } as usize;
            // SAFETY: a PLT slot of the test binary.
            assert_eq!(unsafe { slot_target(bias.wrapping_add(slot)) }, bound, "{name:?}");
            checked += 1;
        }
        assert!(checked > 0, "none of {PLT_CALLEES:?} has a PLT slot");
    }
}
