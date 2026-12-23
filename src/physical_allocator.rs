use core::ptr::{self, NonNull};

const PAGE_SIZE: usize = 4096;

#[repr(C)]
struct FreeBlock {
    next: Option<NonNull<FreeBlock>>,
}

pub struct PhysicalAllocator {
    head: Option<NonNull<FreeBlock>>,
    phys_offset: usize,
    free_pages: usize,
}

// Seguro solo si el acceso se serializa externamente (p. ej. SpinLock).
unsafe impl Send for PhysicalAllocator {}

impl PhysicalAllocator {
    pub const fn new(phys_offset: usize) -> Self {
        Self {
            head: None,
            phys_offset,
            free_pages: 0,
        }
    }

    #[inline]
    const fn phys_to_virt_ptr(&self, phys_addr: usize) -> *mut FreeBlock {
        phys_addr.wrapping_add(self.phys_offset) as *mut FreeBlock
    }

    #[inline]
    const fn virt_to_phys_addr(&self, ptr: *mut FreeBlock) -> usize {
        (ptr as usize).wrapping_sub(self.phys_offset)
    }

    pub fn alloc(&mut self) -> Option<usize> {
        let node = self.head?;
        unsafe {
            self.head = node.as_ref().next;
        }
        self.free_pages -= 1;
        Some(self.virt_to_phys_addr(node.as_ptr()))
    }

    /// # Safety
    /// - `phys_addr` debe estar alineada a `PAGE_SIZE` y pertenecer a RAM mapeada en `phys_offset`.
    /// - La página no debe estar ya en la lista libre ni en uso activo (evita double-free).
    pub unsafe fn free(&mut self, phys_addr: usize) {
        debug_assert!(phys_addr % PAGE_SIZE == 0, "Dirección física no alineada");

        let ptr = self.phys_to_virt_ptr(phys_addr);
        ptr::write(ptr, FreeBlock { next: self.head });
        self.head = NonNull::new(ptr);
        self.free_pages += 1;
    }

    /// # Safety
    /// El rango `[align_up(end_of_kernel, PAGE_SIZE), ram_start + ram_size)` debe ser RAM válida
    /// y accesible bajo `phys_offset` durante la inicialización.
    pub unsafe fn init_range(&mut self, ram_start: usize, ram_size: usize, end_of_kernel: usize) {
        let start = Self::align_up(end_of_kernel.max(ram_start), PAGE_SIZE);
        let end = ram_start.saturating_add(ram_size);

        let mut addr = start;
        while addr.saturating_add(PAGE_SIZE) <= end {
            self.free(addr);
            addr += PAGE_SIZE;
        }
    }

    #[inline]
    pub const fn align_up(addr: usize, align: usize) -> usize {
        debug_assert!(align.is_power_of_two());
        let mask = align - 1;
        addr.saturating_add(mask) & !mask
    }

    #[inline]
    pub const fn free_pages(&self) -> usize {
        self.free_pages
    }
}