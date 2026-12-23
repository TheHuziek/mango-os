use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

use crate::mm::addr::{PhysAddr, PhysFrame, VirtAddr, VirtPage, PAGE_SIZE};
use crate::mm::frame::{BitmapFrameAllocator, FrameAllocError};

pub const ENTRY_COUNT: usize = 512;

// Banderas arquitectónicas Sv39 PTE (bits 0..=9).
pub const PTE_V: u64 = 1 << 0; // Valid
pub const PTE_R: u64 = 1 << 1; // Read
pub const PTE_W: u64 = 1 << 2; // Write
pub const PTE_X: u64 = 1 << 3; // Execute
pub const PTE_U: u64 = 1 << 4; // User
pub const PTE_G: u64 = 1 << 5; // Global
pub const PTE_A: u64 = 1 << 6; // Accessed
pub const PTE_D: u64 = 1 << 7; // Dirty

const PTE_PPN_SHIFT: u64 = 10;
const PTE_PPN_MASK: u64 = ((1u64 << 44) - 1) << PTE_PPN_SHIFT;

// Modo Sv39 en registro `satp` (bits 63..=60 = 8).
const SATP_MODE_SV39: usize = 8usize << 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    FrameAlloc(FrameAllocError),
    AlreadyMapped,
    NotMapped,
    MisalignedSuperpage,
}

impl From<FrameAllocError> for MapError {
    fn from(err: FrameAllocError) -> Self {
        Self::FrameAlloc(err)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct PageTableEntry(u64);

impl PageTableEntry {
    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn is_valid(self) -> bool {
        (self.0 & PTE_V) != 0
    }

    /// Hoja si alguno de los bits R, W o X está activo; si todos son 0, es puntero a siguiente tabla.
    pub const fn is_leaf(self) -> bool {
        (self.0 & (PTE_R | PTE_W | PTE_X)) != 0
    }

    pub const fn flags(self) -> u64 {
        self.0 & 0x3ff
    }

    pub const fn ppn(self) -> usize {
        ((self.0 & PTE_PPN_MASK) >> PTE_PPN_SHIFT) as usize
    }

    pub const fn frame(self) -> PhysFrame {
        PhysFrame::from_ppn(self.ppn())
    }

    pub fn set_table(&mut self, table_frame: PhysFrame, flags: u64) {
        let ppn = (table_frame.ppn() as u64) << PTE_PPN_SHIFT;
        let valid_flags = (flags & 0x3ff) | PTE_V;
        self.0 = ppn | valid_flags;
    }

    pub fn set_leaf(&mut self, frame: PhysFrame, flags: u64) {
        let ppn = (frame.ppn() as u64) << PTE_PPN_SHIFT;
        let leaf_flags = (flags & 0x3ff) | PTE_V | PTE_A | PTE_D;
        self.0 = ppn | leaf_flags;
    }

    pub fn clear(&mut self) {
        self.0 = 0;
    }
}

#[repr(C, align(4096))]
pub struct PageTable {
    entries: [PageTableEntry; ENTRY_COUNT],
}

impl PageTable {
    pub fn zero(&mut self) {
        for entry in self.entries.iter_mut() {
            entry.clear();
        }
    }

    #[inline]
    pub fn entry_mut(&mut self, index: usize) -> &mut PageTableEntry {
        &mut self.entries[index]
    }

    #[inline]
    pub fn entry(&self, index: usize) -> PageTableEntry {
        self.entries[index]
    }

    /// Valor listo para cargar en `satp` (Sv39 + PPN raíz).
    pub fn satp_value(&self, hhdm_offset: usize) -> usize {
        let virt = self as *const Self as usize;
        let phys = virt.wrapping_sub(hhdm_offset);
        let ppn = PhysAddr::new(phys).floor_frame().ppn();
        SATP_MODE_SV39 | ppn
    }

    /// Mapea una página de 4 KiB (`VirtPage` -> `PhysFrame`) recorriendo niveles 2 -> 1 -> 0.
    pub fn map_page(
        &mut self,
        page: VirtPage,
        frame: PhysFrame,
        flags: u64,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<(), MapError> {
        let va = page.start_addr();
        let l2 = va.vpn_index(2);
        let l1 = va.vpn_index(1);
        let l0 = va.vpn_index(0);

        let t1 = self.next_table_mut(l2, hhdm_offset, allocator)?;
        let t0 = t1.next_table_mut(l1, hhdm_offset, allocator)?;

        let pte = t0.entry_mut(l0);
        if pte.is_valid() {
            return Err(MapError::AlreadyMapped);
        }

        pte.set_leaf(frame, flags);
        sfence_vma_addr(va);
        Ok(())
    }

    /// Mapea una superpágina de 2 MiB en nivel 1 (ideal para HHDM y regiones grandes).
    /// Requiere `va` y `pa` alineados a 2 MiB (`512 * 4 KiB`).
    pub fn map_superpage_2m(
        &mut self,
        virt: VirtAddr,
        phys: PhysAddr,
        flags: u64,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<(), MapError> {
        const SUPERPAGE_2M: usize = 512 * PAGE_SIZE;
        if (virt.as_usize() & (SUPERPAGE_2M - 1)) != 0 || (phys.as_usize() & (SUPERPAGE_2M - 1)) != 0 {
            return Err(MapError::MisalignedSuperpage);
        }

        let l2 = virt.vpn_index(2);
        let l1 = virt.vpn_index(1);

        let t1 = self.next_table_mut(l2, hhdm_offset, allocator)?;
        let pte = t1.entry_mut(l1);
        if pte.is_valid() {
            return Err(MapError::AlreadyMapped);
        }

        pte.set_leaf(phys.floor_frame(), flags);
        sfence_vma_addr(virt);
        Ok(())
    }

    /// Desmapea una página de 4 KiB y devuelve su `PhysFrame` si estaba mapeada.
    pub fn unmap_page(&mut self, page: VirtPage, hhdm_offset: usize) -> Result<PhysFrame, MapError> {
        let va = page.start_addr();
        let l2 = va.vpn_index(2);
        let l1 = va.vpn_index(1);
        let l0 = va.vpn_index(0);

        let t1 = self.next_table_mut_existing(l2, hhdm_offset).ok_or(MapError::NotMapped)?;
        let t0 = t1.next_table_mut_existing(l1, hhdm_offset).ok_or(MapError::NotMapped)?;

        let pte = t0.entry_mut(l0);
        if !pte.is_valid() || !pte.is_leaf() {
            return Err(MapError::NotMapped);
        }

        let frame = pte.frame();
        pte.clear();
        sfence_vma_addr(va);
        Ok(frame)
    }

    fn next_table_mut(
        &mut self,
        index: usize,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<&mut PageTable, MapError> {
        let pte = self.entry(index);
        if pte.is_valid() {
            if pte.is_leaf() {
                return Err(MapError::AlreadyMapped);
            }
            let table_virt = pte.frame().start_addr().offset_from_hhdm(hhdm_offset).as_usize();
            Ok(unsafe { &mut *(table_virt as *mut PageTable) })
        } else {
            let frame = allocator.alloc_frame()?;
            let table_virt = frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize();
            let table_ptr = table_virt as *mut PageTable;
            unsafe {
                (*table_ptr).zero();
            }
            self.entry_mut(index).set_table(frame, 0);
            Ok(unsafe { &mut *table_ptr })
        }
    }

    fn next_table_mut_existing(&mut self, index: usize, hhdm_offset: usize) -> Option<&mut PageTable> {
        let pte = self.entry(index);
        if !pte.is_valid() || pte.is_leaf() {
            return None;
        }
        let table_virt = pte.frame().start_addr().offset_from_hhdm(hhdm_offset).as_usize();
        Some(unsafe { &mut *(table_virt as *mut PageTable) })
    }
}

/// Invalida entradas TLB para una dirección virtual específica.
#[inline]
pub fn sfence_vma_addr(va: VirtAddr) {
    unsafe {
        asm!("sfence.vma {}, zero", in(reg) va.as_usize(), options(nostack, preserves_flags));
    }
}

/// Invalida todo el TLB (usar tras cambiar `satp`).
#[inline]
pub fn sfence_vma_all() {
    unsafe {
        asm!("sfence.vma zero, zero", options(nostack, preserves_flags));
    }
}

/// Lectura segura de un PTE volátil (útil al depurar tablas en QEMU/GDB).
pub unsafe fn read_pte_volatile(ptr: *const PageTableEntry) -> PageTableEntry {
    read_volatile(ptr)
}

/// Escritura segura de un PTE volátil.
pub unsafe fn write_pte_volatile(ptr: *mut PageTableEntry, val: PageTableEntry) {
    write_volatile(ptr, val);
}