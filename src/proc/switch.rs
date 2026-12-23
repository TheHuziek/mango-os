use crate::proc::task::{Task, TaskContext};

unsafe extern "C" {
    fn __switch_context(old: *mut TaskContext, new: *const TaskContext, new_satp: usize);
}

/// Cambia de `prev` a `next` y actualiza `satp` solo si difiere del espacio actual.
pub unsafe fn switch_task(prev: &mut Task, next: &mut Task, current_satp: usize) {
    let next_satp = if next.space.satp != current_satp {
        next.space.satp
    } else {
        0
    };
    __switch_context(&mut prev.ctx, &next.ctx, next_satp);
}