use core::fmt;

pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: u32 = 12;
pub const PAGE_MASK: usize = PAGE_SIZE - 1;

// En Sv39, las direcciones virtuales válidas usan 39 bits (bits 0..=38),
// extendidos con el bit 38 hasta el bit 63.
const SV39_VA_BITS: u32 = 39;
const SV39_SIGN_BIT: usize = 1usize << (SV39_VA_BITS - 1);
const SV39_VALID_MASK: usize = (1usize << SV39_VA_BITS) - 1;

// En RISC-V Sv39 el PPN en satp tiene 44 bits (bits 0..=43 -> PA de 56 bits).
const SV39_PA_BITS: u32 = 56;
const SV39_PA_MASK: usize = (1usize << SV39_PA_BITS) - 1;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PhysAddr(usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct VirtAddr(usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct PhysFrame(usize); // Almacena PPN (PhysAddr >> 12)

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct VirtPage(usize); // Almacena VPN (VirtAddr >> 12)

impl PhysAddr {
    #[inline]
    pub const fn new(addr: usize) -> Self {
        Self(addr & SV39_PA_MASK)
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn page_offset(self) -> usize {
        self.0 & PAGE_MASK
    }

    #[inline]
    pub const fn align_down(self) -> Self {
        Self(self.0 & !PAGE_MASK)
    }

    #[inline]
    pub const fn align_up(self) -> Self {
        Self((self.0 + PAGE_MASK) & !PAGE_MASK)
    }

    #[inline]
    pub const fn is_aligned(self) -> bool {
        (self.0 & PAGE_MASK) == 0
    }

    #[inline]
    pub const fn floor_frame(self) -> PhysFrame {
        PhysFrame(self.0 >> PAGE_SHIFT)
    }

    #[inline]
    pub const fn offset_from_hhdm(self, hhdm_offset: usize) -> VirtAddr {
        VirtAddr::new(hhdm_offset.wrapping_add(self.0))
    }
}

impl VirtAddr {
    /// Construye una `VirtAddr` canónica de Sv39 (extiende el signo del bit 38).
    #[inline]
    pub const fn new(addr: usize) -> Self {
        let sign_bit = addr & SV39_SIGN_BIT;
        let canonical = if sign_bit != 0 {
            addr | !SV39_VALID_MASK
        } else {
            addr & SV39_VALID_MASK
        };
        Self(canonical)
    }

    #[inline]
    pub const fn as_usize(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn page_offset(self) -> usize {
        self.0 & PAGE_MASK
    }

    #[inline]
    pub const fn align_down(self) -> Self {
        Self::new(self.0 & !PAGE_MASK)
    }

    #[inline]
    pub const fn align_up(self) -> Self {
        Self::new((self.0 + PAGE_MASK) & !PAGE_MASK)
    }

    #[inline]
    pub const fn is_aligned(self) -> bool {
        (self.0 & PAGE_MASK) == 0
    }

    #[inline]
    pub const fn floor_page(self) -> VirtPage {
        VirtPage(self.0 >> PAGE_SHIFT)
    }

    /// Índices Sv39 de 9 bits por nivel (nivel 2 = raíz, nivel 0 = hoja 4 KiB).
    #[inline]
    pub const fn vpn_index(self, level: usize) -> usize {
        debug_assert!(level < 3);
        (self.0 >> (PAGE_SHIFT + (level as u32) * 9)) & 0x1ff
    }
}

impl PhysFrame {
    #[inline]
    pub const fn from_ppn(ppn: usize) -> Self {
        Self(ppn)
    }

    #[inline]
    pub const fn ppn(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn start_addr(self) -> PhysAddr {
        PhysAddr::new(self.0 << PAGE_SHIFT)
    }
}

impl VirtPage {
    #[inline]
    pub const fn from_vpn(vpn: usize) -> Self {
        Self(vpn)
    }

    #[inline]
    pub const fn vpn(self) -> usize {
        self.0
    }

    #[inline]
    pub const fn start_addr(self) -> VirtAddr {
        VirtAddr::new(self.0 << PAGE_SHIFT)
    }
}

impl fmt::Debug for PhysAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PhysAddr({:#014x})", self.0)
    }
}

impl fmt::Debug for VirtAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VirtAddr({:#018x})", self.0)
    }
}

impl fmt::Debug for PhysFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PhysFrame(ppn={:#x})", self.0)
    }
}

impl fmt::Debug for VirtPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VirtPage(vpn={:#x})", self.0)
    }
}