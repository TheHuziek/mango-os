use crate::mm::addr::{PhysAddr, PhysFrame, VirtAddr, PAGE_SIZE};
use crate::mm::frame::{BitmapFrameAllocator, FrameAllocError};
use crate::mm::paging::{PageTable, PageTableEntry, PTE_G, PTE_U, PTE_V};
use crate::proc::task::AddressSpace;

const SATP_MODE_SV39: usize = 8usize << 60;
const USER_L2_END: usize = 256;

impl AddressSpace {
    /// Crea un espacio de usuario vacío compartiendo la mitad alta (L2 256..512) del kernel.
    pub fn new_user(
        kernel_root: &PageTable,
        hhdm_offset: usize,
        asid: u16,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<Self, FrameAllocError> {
        let root_frame = allocator.alloc_frame()?;
        let root_va = root_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize();
        let root = unsafe { &mut *(root_va as *mut PageTable) };
        root.zero();

        // Compartir mapeos altos del kernel (HHDM, UART, núcleo).
        for idx in USER_L2_END..512 {
            let k_pte = kernel_root.entry(idx);
            if k_pte.is_valid() {
                *root.entry_mut(idx) = k_pte;
            }
        }

        let satp = SATP_MODE_SV39 | ((asid as usize) << 44) | root_frame.ppn();
        Ok(Self {
            root_frame,
            satp,
            asid,
        })
    }

    /// Clona la mitad baja (L2 0..256) copiando marcos de 4 KiB (enfoque simple sin CoW).
    /// Rechaza hojas con `PTE_G` en zona baja para evitar fugas globales.
    pub fn clone_user_from(
        parent_root: &PageTable,
        kernel_root: &PageTable,
        hhdm_offset: usize,
        asid: u16,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<Self, FrameAllocError> {
        let child = Self::new_user(kernel_root, hhdm_offset, asid, allocator)?;
        let child_va = child.root_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize();
        let child_root = unsafe { &mut *(child_va as *mut PageTable) };

        for l2 in 0..USER_L2_END {
            let pte = parent_root.entry(l2);
            if !pte.is_valid() {
                continue;
            }
            if pte.is_leaf() {
                // Gigapágina de usuario (raro, pero soportado si no es Global).
                debug_assert!((pte.flags() & PTE_G) == 0);
                *child_root.entry_mut(l2) = pte;
                continue;
            }
            let cloned_l1 = clone_table_level(pte.frame(), 1, hhdm_offset, allocator)?;
            child_root.entry_mut(l2).set_table(cloned_l1, pte.flags() & !PTE_U);
        }

        Ok(child)
    }
}

fn clone_table_level(
    src_frame: PhysFrame,
    level: usize,
    hhdm_offset: usize,
    allocator: &mut BitmapFrameAllocator,
) -> Result<PhysFrame, FrameAllocError> {
    let src_ptr = src_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize() as *const PageTable;
    let src = unsafe { &*src_ptr };

    let dst_frame = allocator.alloc_frame()?;
    let dst_ptr = dst_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize() as *mut PageTable;
    let dst = unsafe { &mut *dst_ptr };
    dst.zero();

    for i in 0..512 {
        let pte = src.entry(i);
        if !pte.is_valid() {
            continue;
        }
        if level == 0 || pte.is_leaf() {
            // Copiar contenido físico del marco de usuario (4 KiB o 2 MiB).
            let copy_frame = allocator.alloc_frame()?;
            let src_data = pte.frame().start_addr().offset_from_hhdm(hhdm_offset).as_usize() as *const u8;
            let dst_data = copy_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize() as *mut u8;
            unsafe {
                core::ptr::copy_nonoverlapping(src_data, dst_data, PAGE_SIZE);
            }
            let mut new_pte: PageTableEntry = PageTableEntry::empty();
            new_pte.set_leaf(copy_frame, pte.flags() | PTE_U | PTE_V);
            *dst.entry_mut(i) = new_pte;
        } else {
            let sub_frame = clone_table_level(pte.frame(), level - 1, hhdm_offset, allocator)?;
            dst.entry_mut(i).set_table(sub_frame, pte.flags());
        }
    }

    Ok(dst_frame)
}

#[inline]
pub fn is_user_addr(va: VirtAddr) -> bool {
    va.as_usize() < (1usize << 38)
}