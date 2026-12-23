use core::arch::asm;

use crate::mm::addr::{PhysAddr, VirtAddr, VirtPage, PAGE_SIZE};
use crate::mm::frame::{BitmapFrameAllocator, FrameAllocError};
use crate::mm::paging::{
    sfence_vma_all, PageTable, MapError, PTE_G, PTE_R, PTE_W, PTE_X,
};

pub const HHDM_OFFSET: usize = 0xFFFF_FF80_0000_0000;
pub const UART_PHYS_BASE: usize = 0x1000_0000;
pub const UART_VIRT_BASE: usize = HHDM_OFFSET + UART_PHYS_BASE;
const SUPERPAGE_2M: usize = 512 * PAGE_SIZE;

unsafe extern "C" {
    static __kernel_start: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __kernel_end: u8;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootPagingError {
    FrameAlloc(FrameAllocError),
    Map(MapError),
}

impl From<FrameAllocError> for BootPagingError {
    fn from(e: FrameAllocError) -> Self {
        Self::FrameAlloc(e)
    }
}

impl From<MapError> for BootPagingError {
    fn from(e: MapError) -> Self {
        Self::Map(e)
    }
}

/// Construye la tabla raíz Sv39, mapea HHDM, kernel y UART en alto, y activa `satp`.
///
/// # Safety
/// - Debe ejecutarse con interrupciones deshabilitadas (`sstatus.SIE = 0`).
/// - El puntero de pila (`sp`) debe seguir siendo válido tras el cambio de `satp`
///   (p. ej. pila ya en HHDM o en ventana de identidad temporal).
pub unsafe fn enable_sv39_mmu(
    allocator: &mut BitmapFrameAllocator,
    ram_start: PhysAddr,
    ram_end: PhysAddr,
    kernel_virt_bias: usize,
) -> Result<(), BootPagingError> {
    // 1. Asignar tabla raíz de 4 KiB (en arranque temprano, si aún no hay HHDM activo,
    //    usa el traductor PA->VA temporal del linker/boot; aquí asumimos acceso directo).
    let root_frame = allocator.alloc_frame()?;
    let root_ptr = root_frame.start_addr().as_usize() as *mut PageTable;
    let root = &mut *root_ptr;
    root.zero();

    // 2. Mapear RAM física en HHDM con superpáginas de 2 MiB.
    let hhdm_start_pa = ram_start.as_usize() & !(SUPERPAGE_2M - 1);
    let hhdm_end_pa = (ram_end.as_usize() + SUPERPAGE_2M - 1) & !(SUPERPAGE_2M - 1);
    let mut pa = hhdm_start_pa;
    while pa < hhdm_end_pa {
        let va = VirtAddr::new(HHDM_OFFSET.wrapping_add(pa));
        root.map_superpage_2m(va, PhysAddr::new(pa), PTE_R | PTE_W | PTE_G, 0, allocator)?;
        pa += SUPERPAGE_2M;
    }

    // 3. Mapear secciones del kernel en espacio virtual alto (páginas de 4 KiB).
    let k_start = core::ptr::addr_of!(__kernel_start) as usize;
    let text_start = core::ptr::addr_of!(__text_start) as usize;
    let text_end = core::ptr::addr_of!(__text_end) as usize;
    let rodata_start = core::ptr::addr_of!(__rodata_start) as usize;
    let rodata_end = core::ptr::addr_of!(__rodata_end) as usize;
    let data_start = core::ptr::addr_of!(__data_start) as usize;
    let k_end = core::ptr::addr_of!(__kernel_end) as usize;

    map_range_4k(root, text_start, text_end, kernel_virt_bias, PTE_R | PTE_X | PTE_G, allocator)?;
    map_range_4k(root, rodata_start, rodata_end, kernel_virt_bias, PTE_R | PTE_G, allocator)?;
    map_range_4k(root, data_start, k_end, kernel_virt_bias, PTE_R | PTE_W | PTE_G, allocator)?;

    // 4. Mapeo de identidad temporal del rango del kernel para sobrevivir la instrucción
    //    inmediata tras `csrw satp` si el PC aún no saltó a dirección alta.
    let id_start = k_start & !(PAGE_SIZE - 1);
    let id_end = (k_end + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let mut id_pa = id_start;
    while id_pa < id_end {
        let page = VirtAddr::new(id_pa).floor_page();
        let frame = PhysAddr::new(id_pa).floor_frame();
        let _ = root.map_page(page, frame, PTE_R | PTE_W | PTE_X, 0, allocator);
        id_pa += PAGE_SIZE;
    }

    // 5. Mapear UART 16550 en alto (alineado a 4 KiB).
    let uart_page_pa = UART_PHYS_BASE & !(PAGE_SIZE - 1);
    let uart_page_va = UART_VIRT_BASE & !(PAGE_SIZE - 1);
    root.map_page(
        VirtAddr::new(uart_page_va).floor_page(),
        PhysAddr::new(uart_page_pa).floor_frame(),
        PTE_R | PTE_W | PTE_G,
        0,
        allocator,
    )?;

    // 6. Escribir `satp` (modo Sv39 = 8 en bits 63..=60) y vaciar TLB.
    let satp_val = (8usize << 60) | root_frame.ppn();
    asm!(
        "csrw satp, {val}",
        "sfence.vma zero, zero",
        val = in(reg) satp_val,
        options(nostack, preserves_flags)
    );
    sfence_vma_all();

    // 7. Reubicar `hhdm_offset` en tus llamadas posteriores a `PageTable`
    //    una vez que todo el acceso a tablas pase por `HHDM_OFFSET`.
    let _ = (data_start, VirtPage::from_vpn(0));
    Ok(())
}

unsafe fn map_range_4k(
    root: &mut PageTable,
    phys_start: usize,
    phys_end: usize,
    virt_bias: usize,
    flags: u64,
    allocator: &mut BitmapFrameAllocator,
) -> Result<(), BootPagingError> {
    if phys_end <= phys_start {
        return Ok(());
    }
    let start_aligned = phys_start & !(PAGE_SIZE - 1);
    let end_aligned = (phys_end + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);

    let mut addr = start_aligned;
    while addr < end_aligned {
        let virt = VirtAddr::new(addr.wrapping_add(virt_bias));
        let frame = PhysAddr::new(addr).floor_frame();
        root.map_page(virt.floor_page(), frame, flags, 0, allocator)?;
        addr += PAGE_SIZE;
    }
    Ok(())
}