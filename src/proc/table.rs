use core::fmt::Write;

use crate::mm::addr::{PhysFrame, VirtAddr, VirtPage};
use crate::mm::frame::{BitmapFrameAllocator, FrameAllocError};
use crate::mm::paging::{PageTable, MapError};
use crate::proc::task::{AddressSpace, Task, TaskContext, TaskId, TaskState};
use crate::proc::trap::TrapFrame;

pub const MAX_PROCS: usize = 16;
pub const MAX_OWNED_FRAMES: usize = 64; // Marcos de usuario/pila por proceso (ajustable)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcError {
    TableFull,
    NotFound,
    InvalidState,
    FrameAlloc(FrameAllocError),
    Map(MapError),
}

impl From<FrameAllocError> for ProcError {
    fn from(e: FrameAllocError) -> Self {
        Self::FrameAlloc(e)
    }
}

impl From<MapError> for ProcError {
    fn from(e: MapError) -> Self {
        Self::Map(e)
    }
}

/// Registro de un marco físico asignado a un proceso (para limpiarlo en `exit`/`kill`).
#[derive(Debug, Clone, Copy)]
pub struct OwnedFrame {
    pub frame: PhysFrame,
    pub mapped_page: Option<VirtPage>,
}

pub struct ProcSlot {
    pub occupied: bool,
    pub task: Task,
    pub trap_frame: TrapFrame,
    pub name: [u8; 16],
    pub name_len: usize,
    pub owned_frames: [Option<OwnedFrame>; MAX_OWNED_FRAMES],
    pub owned_count: usize,
}

impl ProcSlot {
    const fn empty() -> Self {
        Self {
            occupied: false,
            task: Task {
                id: 0,
                state: TaskState::Exited(0),
                ctx: TaskContext {
                    ra: 0,
                    sp: 0,
                    s: [0; 12],
                },
                space: AddressSpace {
                    root_frame: PhysFrame::from_ppn(0),
                    satp: 0,
                    asid: 0,
                },
                kernel_stack_top: VirtAddr::new(0),
                user_entry: None,
                exit_code: None,
            },
            trap_frame: TrapFrame {
                ra: 0, sp: 0, gp: 0, tp: 0, t0: 0, t1: 0, t2: 0, s0: 0, s1: 0,
                a0: 0, a1: 0, a2: 0, a3: 0, a4: 0, a5: 0, a6: 0, a7: 0,
                s2: 0, s3: 0, s4: 0, s5: 0, s6: 0, s7: 0, s8: 0, s9: 0, s10: 0, s11: 0,
                t3: 0, t4: 0, t5: 0, t6: 0,
                sstatus: 0, sepc: 0, user_satp: 0, kernel_sp: 0, kernel_tp: 0,
            },
            name: [0; 16],
            name_len: 0,
            owned_frames: [None; MAX_OWNED_FRAMES],
            owned_count: 0,
        }
    }

    pub fn track_frame(&mut self, frame: PhysFrame, mapped_page: Option<VirtPage>) -> bool {
        if self.owned_count >= MAX_OWNED_FRAMES {
            return false;
        }
        self.owned_frames[self.owned_count] = Some(OwnedFrame { frame, mapped_page });
        self.owned_count += 1;
        true
    }
}

pub struct ProcTable<const N: usize = MAX_PROCS> {
    slots: [ProcSlot; N],
    next_pid: TaskId,
    current_idx: Option<usize>,
}

impl<const N: usize> ProcTable<N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { ProcSlot::empty() }; N],
            next_pid: 1,
            current_idx: None,
        }
    }

    /// Crea un proceso con su propio `AddressSpace` Sv39 y `TrapFrame` listo para `sret`.
    /// La carga de segmentos y mapeo con `PTE_U` se registra en `slot.track_frame(...)`.
    pub fn spawn(
        &mut self,
        name: &str,
        kernel_root: &PageTable,
        hhdm_offset: usize,
        entry_pc: VirtAddr,
        user_sp: VirtAddr,
        kernel_stack_top: VirtAddr,
        hart_id: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<(TaskId, usize), ProcError> {
        let idx = self
            .slots
            .iter()
            .position(|s| !s.occupied)
            .ok_or(ProcError::TableFull)?;

        let pid = self.next_pid;
        self.next_pid += 1;
        let asid = (pid & 0xffff) as u16;

        let space = AddressSpace::new_user(kernel_root, hhdm_offset, asid, allocator)?;
        let tf = TrapFrame::new_user_entry(
            entry_pc.as_usize(),
            user_sp.as_usize(),
            space.satp,
            kernel_stack_top.as_usize(),
            hart_id,
        );

        let slot = &mut self.slots[idx];
        *slot = ProcSlot::empty();
        slot.occupied = true;
        slot.trap_frame = tf;
        slot.task = Task {
            id: pid,
            state: TaskState::Ready,
            ctx: TaskContext::default(),
            space,
            kernel_stack_top,
            user_entry: Some(entry_pc),
            exit_code: None,
        };

        let bytes = name.as_bytes();
        let copy_len = bytes.len().min(16);
        slot.name[..copy_len].copy_from_slice(&bytes[..copy_len]);
        slot.name_len = copy_len;

        Ok((pid, idx))
    }

    /// Registra un marco físico asignado a `idx` para que `exit`/`kill` lo devuelva al allocator.
    pub fn register_owned_frame(
        &mut self,
        idx: usize,
        frame: PhysFrame,
        mapped_page: Option<VirtPage>,
    ) -> Result<(), ProcError> {
        let slot = self.slots.get_mut(idx).filter(|s| s.occupied).ok_or(ProcError::NotFound)?;
        if !slot.track_frame(frame, mapped_page) {
            return Err(ProcError::TableFull);
        }
        Ok(())
    }

    /// Termina un proceso (por `syscall exit` o fallo), desmapea sus páginas de usuario
    /// y libera sus marcos físicos (incluyendo la tabla raíz Sv39) al `BitmapFrameAllocator`.
    pub fn exit_and_reap(
        &mut self,
        pid: TaskId,
        code: i32,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<(), ProcError> {
        let idx = self
            .slots
            .iter()
            .position(|s| s.occupied && s.task.id == pid)
            .ok_or(ProcError::NotFound)?;

        let slot = &mut self.slots[idx];
        slot.task.state = TaskState::Exited(code);
        slot.task.exit_code = Some(code);

        // 1. Desmapear páginas de usuario registradas y devolver marcos al allocator.
        let root_va = slot.task.space.root_frame.start_addr().offset_from_hhdm(hhdm_offset).as_usize();
        let root = unsafe { &mut *(root_va as *mut PageTable) };

        for i in 0..slot.owned_count {
            if let Some(owned) = slot.owned_frames[i].take() {
                if let Some(page) = owned.mapped_page {
                    let _ = root.unmap_page(page, hhdm_offset);
                }
                let _ = allocator.free_frame(owned.frame);
            }
        }
        slot.owned_count = 0;

        // 2. Limpiar mitad baja L2 (0..256) y liberar tabla raíz Sv39 del proceso.
        for l2 in 0..256 {
            slot.task.space.root_frame.ppn(); // Mantener invariante explícito
            root.entry_mut(l2).clear();
        }
        let _ = allocator.free_frame(slot.task.space.root_frame);

        // 3. Liberar ranura.
        slot.occupied = false;
        if self.current_idx == Some(idx) {
            self.current_idx = None;
        }
        Ok(())
    }

    /// Mata un proceso por PID (equivalente a salida por señal).
    pub fn kill(
        &mut self,
        pid: TaskId,
        hhdm_offset: usize,
        allocator: &mut BitmapFrameAllocator,
    ) -> Result<(), ProcError> {
        self.exit_and_reap(pid, -9, hhdm_offset, allocator)
    }

    /// Escribe una tabla `ps` legible hacia cualquier escritor `core::fmt::Write` (p. ej. UART).
    pub fn write_ps<W: Write>(&self, out: &mut W) -> core::fmt::Result {
        writeln!(out, "PID   STATE     ENTRY              NAME")?;
        for slot in self.slots.iter() {
            if !slot.occupied {
                continue;
            }
            let state_str = match slot.task.state {
                TaskState::Ready => "READY",
                TaskState::Running => "RUNNING",
                TaskState::Blocked => "BLOCKED",
                TaskState::Exited(_) => "EXITED",
            };
            let entry = slot.task.user_entry.map(|v| v.as_usize()).unwrap_or(0);
            let name = core::str::from_utf8(&slot.name[..slot.name_len]).unwrap_or("?");
            writeln!(out, "{:<5} {:<9} {:#018x} {}", slot.task.id, state_str, entry, name)?;
        }
        Ok(())
    }

    pub fn trap_frame_mut(&mut self, idx: usize) -> Option<&mut TrapFrame> {
        self.slots.get_mut(idx).filter(|s| s.occupied).map(|s| &mut s.trap_frame)
    }

    pub fn current(&self) -> Option<usize> {
        self.current_idx
    }

    pub fn set_current(&mut self, idx: Option<usize>) {
        self.current_idx = idx;
    }
}