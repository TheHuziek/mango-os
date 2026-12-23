# src/proc/trap.S
.section .text
.balign 4
.globl user_trap_entry
user_trap_entry:
    # Intercambia sp (usuario) con sscratch (&mut TrapFrame en espacio alto)
    csrrw sp, sscratch, sp

    # Guardar GPRs en TrapFrame (sp ahora apunta a TrapFrame)
    sd ra,    0(sp)
    sd gp,   16(sp)
    sd tp,   24(sp)
    sd t0,   32(sp)
    sd t1,   40(sp)
    sd t2,   48(sp)
    sd s0,   56(sp)
    sd s1,   64(sp)
    sd a0,   72(sp)
    sd a1,   80(sp)
    sd a2,   88(sp)
    sd a3,   96(sp)
    sd a4,  104(sp)
    sd a5,  112(sp)
    sd a6,  120(sp)
    sd a7,  128(sp)
    sd s2,  136(sp)
    sd s3,  144(sp)
    sd s4,  152(sp)
    sd s5,  160(sp)
    sd s6,  168(sp)
    sd s7,  176(sp)
    sd s8,  184(sp)
    sd s9,  192(sp)
    sd s10, 200(sp)
    sd s11, 208(sp)
    sd t3,  216(sp)
    sd t4,  224(sp)
    sd t5,  232(sp)
    sd t6,  240(sp)

    # Guardar sp de usuario (estaba en sscratch)
    csrr t0, sscratch
    sd   t0, 8(sp)

    # Guardar CSRs del trap
    csrr t1, sstatus
    sd   t1, 248(sp)
    csrr t2, sepc
    sd   t2, 256(sp)

    # Pasar &mut TrapFrame en a0 y cambiar a pila/tp del kernel
    mv   a0, sp
    ld   sp, 272(a0)
    ld   tp, 280(a0)

    # Restaurar sscratch = 0 mientras corremos en S-mode
    csrw sscratch, zero

    call rust_user_trap_handler
    # rust_user_trap_handler devuelve *mut TrapFrame en a0 y cae en return_to_user

.globl return_to_user
return_to_user:
    # a0 = *mut TrapFrame del proceso a ejecutar
    csrw sscratch, a0

    ld   t1, 248(a0)        # sstatus (debe tener SPP=0 para U-mode)
    ld   t2, 256(a0)        # sepc
    ld   t3, 264(a0)        # user_satp

    csrw sstatus, t1
    csrw sepc, t2

    # Cambiar a la tabla Sv39 del proceso si user_satp != 0
    beqz t3, 1f
    csrw satp, t3
    sfence.vma zero, zero
1:
    # Restaurar GPRs (excepto sp, que se restaura al final)
    ld ra,    0(a0)
    ld gp,   16(a0)
    ld tp,   24(a0)
    ld t0,   32(a0)
    ld t1,   40(a0)
    ld t2,   48(a0)
    ld s0,   56(a0)
    ld s1,   64(a0)
    ld s2,  136(a0)
    ld s3,  144(a0)
    ld s4,  152(a0)
    ld s5,  160(a0)
    ld s6,  168(a0)
    ld s7,  176(a0)
    ld s8,  184(a0)
    ld s9,  192(a0)
    ld s10, 200(a0)
    ld s11, 208(a0)
    ld t3,  216(a0)
    ld t4,  224(a0)
    ld t5,  232(a0)
    ld t6,  240(a0)

    # Cargar a1..a7 y luego sp de usuario, dejando a0 al final
    ld a1,   80(a0)
    ld a2,   88(a0)
    ld a3,   96(a0)
    ld a4,  104(a0)
    ld a5,  112(a0)
    ld a6,  120(a0)
    ld a7,  128(a0)
    ld sp,    8(a0)
    ld a0,   72(a0)

    sret