use core::sync::atomic::{AtomicUsize, Ordering};
use crate::Uart;

/// Capacidad potencia de 2 para evitar módulo (%) y permitir máscaras baratas.
pub struct RxRingBuffer<const N: usize> {
    buf: [u8; N],
    head: AtomicUsize, // Índice de escritura (productor: ISR o polling)
    tail: AtomicUsize, // Índice de lectura (consumidor: shell)
}

impl<const N: usize> RxRingBuffer<N> {
    pub const fn new() -> Self {
        const { assert!(N >= 2 && N.is_power_of_two(), "N debe ser potencia de 2 >= 2") };
        Self {
            buf: [0; N],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Inserta un byte; si el buffer está lleno, descarta el byte más antiguo
    /// (evita bloquear o perder sincronía en ráfagas de UART).
    pub fn push_overwrite(&self, byte: u8) {
        let head = self.head.load(Ordering::Relaxed);
        let next_head = (head + 1) & (N - 1);
        let tail = self.tail.load(Ordering::Acquire);

        if next_head == tail {
            // Avanza tail descartando el byte más viejo
            let next_tail = (tail + 1) & (N - 1);
            self.tail.store(next_tail, Ordering::Release);
        }

        unsafe {
            // Seguro en SPSC con Acquire/Release; en IRQ de RISC-V usa un solo productor.
            let slot = (&self.buf as *const [u8; N] as *mut u8).add(head);
            slot.write_volatile(byte);
        }
        self.head.store(next_head, Ordering::Release);
    }

    pub fn pop(&self) -> Option<u8> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }

        let byte = unsafe {
            let slot = (&self.buf as *const [u8; N]).cast::<u8>().add(tail);
            slot.read_volatile()
        };
        let next_tail = (tail + 1) & (N - 1);
        self.tail.store(next_tail, Ordering::Release);
        Some(byte)
    }
}

/// Drena todo lo que haya disponible en el hardware UART hacia el ring buffer.
/// Llama esto desde tu trap/PLIC handler (RX interrupt) o en cada iteración del loop.
pub fn uart_poll_rx<const N: usize>(uart: &mut Uart, rx_buf: &RxRingBuffer<N>) -> usize {
    let mut drained = 0;
    while let Some(b) = uart.get_char() {
        rx_buf.push_overwrite(b);
        drained += 1;
    }
    drained
}

pub struct MinimalShell<'a, const LINE_CAP: usize> {
    line: [u8; LINE_CAP],
    len: usize,
    write_str: fn(&str),
    satp_reader: fn() -> usize,
    marker: core::marker::PhantomData<&'a ()>,
}

impl<'a, const LINE_CAP: usize> MinimalShell<'a, LINE_CAP> {
    pub const fn new(write_str: fn(&str), satp_reader: fn() -> usize) -> Self {
        Self {
            line: [0; LINE_CAP],
            len: 0,
            write_str,
            satp_reader,
            marker: core::marker::PhantomData,
        }
    }

    pub fn prompt(&self) {
        (self.write_str)("mango-os> ");
    }

    /// Procesa todos los bytes pendientes en el ring buffer sin bloquear.
    pub fn tick<const N: usize>(&mut self, rx_buf: &RxRingBuffer<N>) {
        while let Some(byte) = rx_buf.pop() {
            match byte {
                b'\r' | b'\n' => {
                    (self.write_str)("\r\n");
                    if self.len > 0 {
                        self.dispatch();
                        self.len = 0;
                    }
                    self.prompt();
                }
                0x08 | 0x7f => {
                    // Backspace / DEL
                    if self.len > 0 {
                        self.len -= 1;
                        (self.write_str)("\x08 \x08");
                    }
                }
                0x03 => {
                    // Ctrl+C: limpia línea actual
                    self.len = 0;
                    (self.write_str)("^C\r\n");
                    self.prompt();
                }
                b if b.is_ascii_graphic() || b == b' ' => {
                    if self.len < LINE_CAP {
                        self.line[self.len] = b;
                        self.len += 1;
                        let s = unsafe { core::str::from_utf8_unchecked(&self.line[self.len - 1..self.len]) };
                        (self.write_str)(s);
                    }
                }
                _ => {}
            }
        }
    }

    fn dispatch(&self) {
        let raw = core::str::from_utf8(&self.line[..self.len]).unwrap_or("");
        let cmd = raw.trim_matches(|c: char| c == '\r' || c == '\n' || c == ' ' || c == '\t');
        if cmd.is_empty() {
            return;
        }

        match cmd {
            "ping" => (self.write_str)("pong\r\n"),
            "help" => (self.write_str)("comandos: ping, help, clear, satp, echo <texto>\r\n"),
            "clear" => (self.write_str)("\x1b[2J\x1b[H"),
            "satp" => {
                let val = (self.satp_reader)();
                let mode = val >> 60;
                let ppn = val & ((1usize << 44) - 1);
                print_hex_kv(self.write_str, "satp=", val);
                print_hex_kv(self.write_str, " mode=", mode);
                print_hex_kv(self.write_str, " ppn=", ppn);
                (self.write_str)("\r\n");
            }
            _ if cmd.starts_with("echo ") => {
                (self.write_str)(&cmd[5..]);
                (self.write_str)("\r\n");
            }
            _ => {
                (self.write_str)("comando desconocido: ");
                (self.write_str)(cmd);
                (self.write_str)("\r\n");
            }
        }
    }
}

fn print_hex_kv(write_str: fn(&str), label: &str, val: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = [0u8; 2 + 16];
    out[0] = b'0';
    out[1] = b'x';
    for i in 0..16 {
        let shift = (15 - i) * 4;
        out[2 + i] = HEX[(val >> shift) & 0xf];
    }
    write_str(label);
    let s = unsafe { core::str::from_utf8_unchecked(&out) };
    write_str(s);
}