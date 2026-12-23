use crate::mm::addr::{PhysAddr, PhysFrame, PAGE_SIZE};

/// Máximo de marcos físicos rastreados por el bitmap estático inicial.
/// 262_144 marcos * 4 KiB = 1 GiB de RAM (32 KiB de bitmap en .bss).
pub const MAX_FRAMES: usize = 262_144;
const BITMAP_WORDS: usize = MAX_FRAMES / 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameAllocError {
    OutOfMemory,
    InvalidRange,
    AlreadyReserved,
}

/// Asignador de marcos físicos basado en bitmap (bit `0` = libre, bit `1` = ocupado/reservado).
pub struct BitmapFrameAllocator {
    bitmap: [u64; BITMAP_WORDS],
    base_ppn: usize,
    total_frames: usize,
    free_frames: usize,
    next_hint: usize,
}

impl BitmapFrameAllocator {
    pub const fn new() -> Self {
        Self {
            bitmap: [u64::MAX; BITMAP_WORDS], // Todo ocupado hasta inicializar rangos de RAM
            base_ppn: 0,
            total_frames: 0,
            free_frames: 0,
            next_hint: 0,
        }
    }

    /// Inicializa el espacio gestionado a partir de una región de RAM física `[start, end)`.
    pub fn init_region(&mut self, start: PhysAddr, end: PhysAddr) -> Result<(), FrameAllocError> {
        if end.as_usize() <= start.as_usize() {
            return Err(FrameAllocError::InvalidRange);
        }

        let start_ppn = start.align_up().floor_frame().ppn();
        let end_ppn = end.align_down().floor_frame().ppn();
        if end_ppn <= start_ppn {
            return Err(FrameAllocError::InvalidRange);
        }

        let count = (end_ppn - start_ppn).min(MAX_FRAMES);
        self.base_ppn = start_ppn;
        self.total_frames = count;
        self.free_frames = 0;
        self.next_hint = 0;

        // Marca todo ocupado inicialmente y libera explícitamente el rango útil.
        self.bitmap = [u64::MAX; BITMAP_WORDS];
        for rel in 0..count {
            self.clear_bit(rel);
            self.free_frames += 1;
        }

        Ok(())
    }

    /// Marca como ocupados todos los marcos que intersectan `[start, end)`
    /// (útil para el binario del kernel, DTB, initrd o zonas MMIO).
    pub fn reserve_range(&mut self, start: PhysAddr, end: PhysAddr) {
        if self.total_frames == 0 || end.as_usize() <= start.as_usize() {
            return;
        }

        let res_start_ppn = start.align_down().floor_frame().ppn();
        let res_end_ppn = end.align_up().floor_frame().ppn();
        let mem_end_ppn = self.base_ppn + self.total_frames;

        let clamped_start = res_start_ppn.max(self.base_ppn);
        let clamped_end = res_end_ppn.min(mem_end_ppn);
        if clamped_end <= clamped_start {
            return;
        }

        for ppn in clamped_start..clamped_end {
            let rel = ppn - self.base_ppn;
            if !self.test_bit(rel) {
                self.set_bit(rel);
                self.free_frames = self.free_frames.saturating_sub(1);
            }
        }
    }

    /// Asigna un marco físico libre de 4 KiB.
    pub fn alloc_frame(&mut self) -> Result<PhysFrame, FrameAllocError> {
        if self.free_frames == 0 {
            return Err(FrameAllocError::OutOfMemory);
        }

        for offset in 0..self.total_frames {
            let rel = (self.next_hint + offset) % self.total_frames;
            if !self.test_bit(rel) {
                self.set_bit(rel);
                self.free_frames -= 1;
                self.next_hint = (rel + 1) % self.total_frames;
                return Ok(PhysFrame::from_ppn(self.base_ppn + rel));
            }
        }

        Err(FrameAllocError::OutOfMemory)
    }

    /// Libera un marco previamente asignado.
    pub fn free_frame(&mut self, frame: PhysFrame) -> Result<(), FrameAllocError> {
        let ppn = frame.ppn();
        let end_ppn = self.base_ppn + self.total_frames;
        if ppn < self.base_ppn || ppn >= end_ppn {
            return Err(FrameAllocError::InvalidRange);
        }

        let rel = ppn - self.base_ppn;
        if !self.test_bit(rel) {
            return Err(FrameAllocError::AlreadyReserved);
        }

        self.clear_bit(rel);
        self.free_frames += 1;
        if rel < self.next_hint {
            self.next_hint = rel;
        }
        Ok(())
    }

    #[inline]
    pub const fn free_frames(&self) -> usize {
        self.free_frames
    }

    #[inline]
    pub const fn total_frames(&self) -> usize {
        self.total_frames
    }

    #[inline]
    fn test_bit(&self, rel: usize) -> bool {
        let word = rel / 64;
        let bit = rel % 64;
        (self.bitmap[word] & (1u64 << bit)) != 0
    }

    #[inline]
    fn set_bit(&mut self, rel: usize) {
        let word = rel / 64;
        let bit = rel % 64;
        self.bitmap[word] |= 1u64 << bit;
    }

    #[inline]
    fn clear_bit(&mut self, rel: usize) {
        let word = rel / 64;
        let bit = rel % 64;
        self.bitmap[word] &= !(1u64 << bit);
    }
}

/// Helper para calcular el tamaño en bytes de un bloque contiguo de `n` marcos.
#[inline]
pub const fn frames_to_bytes(frames: usize) -> usize {
    frames.saturating_mul(PAGE_SIZE)
}