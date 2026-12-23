use crate::mm::addr::{PhysFrame, VirtAddr};
use crate::mm::paging::PTE_U;

pub type TaskId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Blocked,
    Exited(i32),
}

/// Registros callee-saved guardados en cada context switch.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct TaskContext {
    pub ra: usize,
    pub sp: usize,
    pub s: [usize; 12], // s0..s11
}

/// Espacio de direcciones propio del proceso en Sv39.
pub struct AddressSpace {
    pub root_frame: PhysFrame, // Tabla raíz Sv39 (4 KiB)
    pub satp: usize,           // (8 << 60) | (asid << 44) | ppn
    pub asid: u16,             // 0..=65535 (si no usas ASID, fija 0)
}

pub struct Task {
    pub id: TaskId,
    pub state: TaskState,
    pub ctx: TaskContext,
    pub space: AddressSpace,
    /// Tope virtual (en espacio alto del kernel) de la pila de traps/syscalls.
    pub kernel_stack_top: VirtAddr,
    /// Punto de entrada en U-mode (si aplica).
    pub user_entry: Option<VirtAddr>,
    pub exit_code: Option<i32>,
}

/// Banderas estándar para páginas de usuario en Sv39.
pub const USER_CODE_FLAGS: u64 = PTE_U | (1 << 0) | (1 << 1) | (1 << 3); // V | R | X | U
pub const USER_DATA_FLAGS: u64 = PTE_U | (1 << 0) | (1 << 1) | (1 << 2); // V | R | W | U