#![no_std]
#![no_main]
use core::arch::{asm, global_asm};
use core::fmt::Write;
use core::panic::PanicInfo;
use fdt::Fdt; // Importamos las herramientas de formateo
use crate::proc::trap::{TrapFrame, SSTATUS_SPP};
global_asm!(include_str!("asm/boot.S"));
global_asm!(include_str!("asm/trapvector.S"));
unsafe extern "C" {
    fn trap_vector();
    fn user_trap_entry();
    fn return_to_user(tf: *mut TrapFrame) -> !;
}
mod proc;
mod shell;
use crate::shell::{MinimalShell, RxRingBuffer};
mod physical_allocator;
mod uart;
use crate::uart::Uart;
use crate::shell::uart_poll_rx;
//use fdt::Fdt;
//inicializar el plic
const PLIC_BASE: usize = 0x0c00_0000;
const UART_IRQ: u32 = 10; // QEMU asigna el IRQ 10 al UART0

const PLIC_PRIORITY: usize = PLIC_BASE + (UART_IRQ as usize) * 4;
const PLIC_SENABLE: usize = PLIC_BASE + 0x2080;
const PLIC_STHRESHOLD: usize = PLIC_BASE + 0x20_1000;
const PLIC_SCLAIM: usize = PLIC_BASE + 0x20_1004;
// La dirección de memoria donde QEMU mapea el UART 16550A
const UART_BASE: usize = 0x1000_0000;
// Ejemplo de redefinición del puntero base del UART en Rust
const UART_VIRT_BASE: usize = 0xFFFF_FFFF_1000_0000;

static RX_RING: RxRingBuffer<256> = RxRingBuffer::new();


#[unsafe(no_mangle)]
pub extern "C" fn rust_main(_hartid: usize, dtb: usize) -> ! {
    let mut uart = Uart::new(UART_BASE);
    let _ = writeln!(uart, "inicializando las interrupciones");
    //1 configurar el uart para comunicacion
    uart.enable_rx_interrupt();
    unsafe {
        // le damos prioridad 1 a uart para que importe tiene que ser mayor a 0
        core::ptr::write_volatile(PLIC_PRIORITY as *mut u32, 1);
        //habilitar el IRQ 10 en S-Mode
        core::ptr::write_volatile(PLIC_SENABLE as *mut u32, 1 << UART_IRQ);
        //aceptar interrupciones de cualquier prioridad mayor a 0
        core::ptr::write_volatile(PLIC_STHRESHOLD as *mut u32, 0);
    }
    // 3. Configurar CPU (CSRs)
    unsafe {
        // Declaramos que la etiqueta 'trap_vector' existe en ensamblador

        // stvec: Apuntamos el vector de interrupciones a nuestro código en boot.S
        asm!("csrw stvec, {}", in(reg) trap_vector as *const() as usize);

        // sie: Habilitamos "External Interrupts" (Bit 9)
        asm!("csrs sie, {}", in(reg) 1 << 9);

        // sstatus: Habilitamos interrupciones globales para S-mode (Bit 1)
        asm!("csrs sstatus, {}", in(reg) 1 << 1);
    }
    
    let fdt = unsafe {
        Fdt::from_ptr(dtb as *const u8)
            .expect("El puntero DTB es inválido o el formato es incorrecto")
    };
    let _ = writeln!(uart, "hay {} cpus", fdt.cpus().count());
    let memory = fdt.memory();
    let mut physical_allocator: physical_allocator::PhysicalAllocator =
        physical_allocator::PhysicalAllocator::new();
    // 2. Encontrar el final real del kernel en memoria
    let kernel_end_addr = rust_main as *const () as usize ;
    for region in memory.regions() {
        let start = region.starting_address as usize;
        let size = region.size.unwrap_or(0);
        let alloc_start = if start <= kernel_end_addr {
                // Si la RAM incluye al kernel, empezamos justo después, alineado a 4KB
                align_up(kernel_end_addr, 4096)
            } else {
                align_up(start, 4096)
            };
            let _size_to_add = (start + size) - alloc_start;
            physical_allocator.init_allocator(start, size, kernel_end_addr);
        // Aquí es donde enviarías 'start' y 'size' a tu Asignador Físico
        // (tu Free List o Bitmap) para inicializarlo.
        // init_physical_allocator(start, size);
    }
    run_shell(&mut uart); 
    loop {
        unsafe { asm!("wfi") }
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_user_trap_handler(tf: *mut TrapFrame) -> *mut TrapFrame {
    let frame = unsafe { &mut *tf };
    let scause: usize;
    let stval: usize;
    unsafe {
        core::arch::asm!("csrr {}, scause", out(reg) scause);
        core::arch::asm!("csrr {}, stval", out(reg) stval);
    }

    let is_interrupt = (scause >> 63) != 0;
    let code = scause & !(1usize << 63);

    if !is_interrupt && code == 8 {
        // ecall desde U-mode: convención Linux/RISC-V -> syscall en a7, args en a0..a5
        let sys_nr = frame.a7;
        let arg0 = frame.a0;
        frame.a0 = dispatch_syscall(sys_nr, arg0);
        frame.sepc = frame.sepc.wrapping_add(4); // Avanza tras `ecall`
    } else {
        // Page fault (12/13/15) o excepción no manejada: termina/aísla el proceso.
        let _ = stval;
        // En un scheduler real aquí marcarías TaskState::Exited y elegirías otro TrapFrame.
        loop {
            core::hint::spin_loop();
        }
    }

    // Garantiza que `sret` siempre regrese a U-mode (SPP = 0).
    frame.sstatus &= !SSTATUS_SPP;
    tf
}
/// Instala `user_trap_entry` en `stvec` (modo Direct = 0).
pub unsafe fn install_user_trap_vector() {
    let addr = user_trap_entry as usize;
    core::arch::asm!(
        "csrw stvec, {addr}",
        addr = in(reg) addr,
        options(nostack, preserves_flags)
    );
}
fn dispatch_syscall(nr: usize, arg0: usize) -> usize {
    match nr {
        // Ejemplo: write(fd=1, buf_ptr, len) o debug_putc(arg0)
        0 => {
            let _ = arg0;
            0
        }
        _ => usize::MAX, // -ENOSYS
    }
}

/// Lanza el primer proceso en U-mode.
///
/// # Safety
/// - `tf` debe vivir en espacio alto del kernel (compartido en L2 256..512 del `user_satp`).
/// - `entry_pc` y `user_sp` deben estar mapeados en el `AddressSpace` del proceso con `PTE_U`.
pub unsafe fn launch_first_user_process(tf: *mut TrapFrame) -> ! {
    install_user_trap_vector();
    return_to_user(tf)
}
fn read_satp() -> usize {
    let val: usize;
    unsafe { core::arch::asm!("csrr {}, satp", out(reg) val) };
    val
}

pub fn run_shell(mut uart: &mut Uart) -> ! {
    let mut shell = MinimalShell::<128>::new(uart_write_str, read_satp);
    shell.prompt();

    loop {
        // 1. Drena el FIFO del UART (también puedes llamar esto desde el IRQ handler)
        let _ = uart_poll_rx(uart, &RX_RING);
        // 2. Avanza la máquina de estados de la shell
        shell.tick(&RX_RING);
        core::hint::spin_loop();
    }
}
fn align_up(addr: usize, align: usize) -> usize {
    (addr + align - 1) & !(align - 1)
}
fn read_time() -> u64 {
    let mut time: u64;
    unsafe { core::arch::asm!("csrr {} ,time",out(reg) time) }
    time
}
// // Leer el tiempo actual desde el registro CSR 'time' (solo lectura en S-mode)
// fn sbi_timer_set(stime_value: u64) {
//     let _error: isize;
//     let _value: usize;
//     unsafe {
//         core::arch::asm!(
//             "ecall",
//             inout("a0") stime_value as usize => _error,
//             lateout("a1") _value,
//             in("a6") 0,          // FID = 0
//             in("a7") 0x5449_4D45, // EID = TIME
//         );
//     }
// }
// Este es el código que se ejecuta cada vez que ocurre una interrupción
fn uart_interrupt_handler() {
    // Reutilizamos una sola instancia
    let mut uart = Uart::new(UART_BASE);

    // Leemos todos los caracteres disponibles en la FIFO
    while let Some(c) = uart.get_char() {
        if c == b'\r' {
            let _ = writeln!(uart, "");
        } else {
            uart.put_char(c);
        }
    }
}
#[unsafe(no_mangle)]

pub extern "C" fn rust_trap_handler() {
    let cause: usize;
    unsafe {
        core::arch::asm!("csrr {}, scause", out(reg) cause);
    }

    // En RISC-V 64-bit, el bit MSB (bit 63) indica si es interrupción o excepción
    let is_interrupt = (cause & (1 << 63)) != 0;
    let code = cause & !(1 << 63);

    if is_interrupt {
        match code {
            9 => {
                // 1. Reclamar (Claim) la interrupción en el PLIC
                let irq = unsafe { core::ptr::read_volatile(PLIC_SCLAIM as *const u32) };

                // if irq == UART_IRQ {
                //     uart_interrupt_handler();
                // }

                // 2. Completar (Complete): Notificar al PLIC que la IRQ fue atendida
                if irq != 0 {
                    unsafe {
                        core::ptr::write_volatile(PLIC_SCLAIM as *mut u32, irq);
                    }
                }
            }
            _ => {}
        }
    } else {

        panic!("Unhandled exception {}",code);
        // Manejar excepciones aquí
    }
}


#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let mut uart = Uart::new(UART_BASE);
    let _ = writeln!(uart, "\n[KERNEL PANIC]");
    let _ = writeln!(uart, "{}", info);
    loop {
        unsafe { asm!("wfi") }
    }
}
fn uart_write_str(s: &str) {
    // Ajusta al nombre real de tu función/singleton de UART en MangoOS
    Uart::write_str(&mut Uart::new(UART_BASE), s);
}