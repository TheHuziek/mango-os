use core::mem::offset_of;

/// Marco de registros guardado en cada trap desde U-mode (o preparado para el primer `sret`).
/// `x0` (zero) no se almacena. Total: 36 * 8 = 288 bytes.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct TrapFrame {
    pub ra: usize,        // x1  (offset 0)
    pub sp: usize,        // x2  (offset 8)
    pub gp: usize,        // x3  (offset 16)
    pub tp: usize,        // x4  (offset 24)
    pub t0: usize,        // x5  (offset 32)
    pub t1: usize,        // x6  (offset 40)
    pub t2: usize,        // x7  (offset 48)
    pub s0: usize,        // x8  (offset 56)
    pub s1: usize,        // x9  (offset 64)
    pub a0: usize,        // x10 (offset 72)
    pub a1: usize,        // x11 (offset 80)
    pub a2: usize,        // x12 (offset 88)
    pub a3: usize,        // x13 (offset 96)
    pub a4: usize,        // x14 (offset 104)
    pub a5: usize,        // x15 (offset 112)
    pub a6: usize,        // x16 (offset 120)
    pub a7: usize,        // x17 (offset 128)
    pub s2: usize,        // x18 (offset 136)
    pub s3: usize,        // x19 (offset 144)
    pub s4: usize,        // x20 (offset 152)
    pub s5: usize,        // x21 (offset 160)
    pub s6: usize,        // x22 (offset 168)
    pub s7: usize,        // x23 (offset 176)
    pub s8: usize,        // x24 (offset 184)
    pub s9: usize,        // x25 (offset 192)
    pub s10: usize,       // x26 (offset 200)
    pub s11: usize,       // x27 (offset 208)
    pub t3: usize,        // x28 (offset 216)
    pub t4: usize,        // x29 (offset 224)
    pub t5: usize,        // x30 (offset 232)
    pub t6: usize,        // x31 (offset 240)
    pub sstatus: usize,   // offset 248
    pub sepc: usize,      // offset 256
    pub user_satp: usize, // offset 264 (Sv39 del proceso)
    pub kernel_sp: usize, // offset 272 (pila de kernel para el próximo trap)
    pub kernel_tp: usize, // offset 280 (hartid / puntero per-CPU en kernel)
}

// Bits relevantes de `sstatus` en RISC-V S-mode.
pub const SSTATUS_SIE: usize = 1 << 1;
pub const SSTATUS_SPIE: usize = 1 << 5;
pub const SSTATUS_SPP: usize = 1 << 8; // 0 = volver a U-mode, 1 = S-mode
pub const SSTATUS_SUM: usize = 1 << 18;

impl TrapFrame {
    /// Prepara el marco inicial para saltar por primera vez a U-mode vía `sret`.
    pub fn new_user_entry(
        entry_pc: usize,
        user_sp: usize,
        user_satp: usize,
        kernel_sp: usize,
        kernel_tp: usize,
    ) -> Self {
        // SPP = 0 (U-mode), SPIE = 1 (habilita interrupciones al entrar a U-mode).
        let sstatus = SSTATUS_SPIE;
        Self {
            sp: user_sp,
            sstatus,
            sepc: entry_pc,
            user_satp,
            kernel_sp,
            kernel_tp,
            ..Self::default()
        }
    }
}

// Verificaciones en tiempo de compilación contra `trap.S`.
const _: () = {
    assert!(offset_of!(TrapFrame, ra) == 0);
    assert!(offset_of!(TrapFrame, sp) == 8);
    assert!(offset_of!(TrapFrame, a0) == 72);
    assert!(offset_of!(TrapFrame, sstatus) == 248);
    assert!(offset_of!(TrapFrame, sepc) == 256);
    assert!(offset_of!(TrapFrame, user_satp) == 264);
    assert!(offset_of!(TrapFrame, kernel_sp) == 272);
    assert!(offset_of!(TrapFrame, kernel_tp) == 280);
};