use crate::mm::addr::{PhysAddr, VirtAddr, PAGE_SIZE};
use crate::mm::frame::{BitmapFrameAllocator, FrameAllocError};
use crate::mm::paging::{PageTable, PageTableEntry, PTE_R, PTE_V, PTE_W, PTE_X};

#[derive(Debug, Clone, Copy)]
pub struct WalkResult {
    pub phys: PhysAddr,
    pub flags: u64,
    pub level: u8, // 0 = 4 KiB, 1 = 2 MiB, 2 = 1 GiB
}

/// Recorre las 3 tablas Sv39 desde `root` (accedidas vía `hhdm_offset`).
pub fn walk_sv39(root: &PageTable, va: VirtAddr, hhdm_offset: usize) -> Option<WalkResult> {
    let mut table = root;
    for level in (0..3).rev() {
        let idx = va.vpn_index(level);
        let pte: PageTableEntry = table.entry(idx);
        if !pte.is_valid() {
            return None;
        }
        if pte.is_leaf() {
            let mask = match level {
                2 => (1usize << 30) - 1,
                1 => (1usize << 21) - 1,
                _ => PAGE_SIZE - 1,
            };
            let base_pa = pte.frame().start_addr().as_usize() & !mask;
            let phys = PhysAddr::new(base_pa | (va.as_usize() & mask));
            return Some(WalkResult {
                phys,
                flags: pte.flags(),
                level: level as u8,
            });
        }
        let next_va = pte.frame().start_addr().offset_from_hhdm(hhdm_offset).as_usize();
        table = unsafe { &*(next_va as *const PageTable) };
    }
    None
}

/// Caché de objetos de tamaño fijo respaldada por una página de 4 KiB (freelist intrusiva).
pub struct SlabCache<const SLOT_SIZE: usize> {
    freelist_head: *mut usize,
    free_slots: usize,
}

unsafe impl<const SLOT_SIZE: usize> Send for SlabCache<SLOT_SIZE> {}

impl<const SLOT_SIZE: usize> SlabCache<SLOT_SIZE> {
    pub const fn new() -> Self {
        const { assert!(SLOT_SIZE >= core::mem::size_of::<usize>() && SLOT_SIZE <= PAGE_SIZE) };
        Self {
            freelist_head: core::ptr::null_mut(),
            free_slots: 0,
        }
    }

    /// Añade un marco recién mapeado en `slab_va` (alineado a 4 KiB) al pool libre.
    pub unsafe fn refill_from_page(&mut self, slab_va: VirtAddr) {
        debug_assert!(slab_va.is_aligned());
        let base = slab_va.as_usize();
        let count = PAGE_SIZE / SLOT_SIZE;
        let mut prev: *mut usize = self.freelist_head;

        for i in (0..count).rev() {
            let slot = (base + i * SLOT_SIZE) as *mut usize;
            slot.write_volatile(prev as usize);
            prev = slot;
        }
        self.freelist_head = prev;
        self.free_slots += count;
    }

    pub unsafe fn alloc(&mut self) -> Option<*mut u8> {
        if self.freelist_head.is_null() {
            return None;
        }
        let slot = self.freelist_head;
        let next = slot.read_volatile() as *mut usize;
        self.freelist_head = next;
        self.free_slots -= 1;
        Some(slot.cast::<u8>())
    }

    pub unsafe fn dealloc(&mut self, ptr: *mut u8) {
        let slot = ptr.cast::<usize>();
        slot.write_volatile(self.freelist_head as usize);
        self.freelist_head = slot;
        self.free_slots += 1;
    }

    /// Helper para mapear una página nueva de heap con permisos de lectura/escritura.
    pub fn map_heap_page(
        root: &mut PageTable,
        va: VirtAddr,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<PhysAddr, FrameAllocError> {
        let frame = allocator.alloc_frame()?;
        let _ = root.map_page(va.floor_page(), frame, PTE_R | PTE_W | PTE_V, hhdm_offset, allocator);
        let _ = PTE_X;
        Ok(frame.start_addr())
    }
}