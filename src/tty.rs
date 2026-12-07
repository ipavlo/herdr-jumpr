use std::sync::atomic::{AtomicBool, Ordering};

static TERMINATE_REQUESTED: AtomicBool = AtomicBool::new(false);
static RESIZE_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyEvent {
    Char(char),
    Escape,
    Backspace,
    Tab,
    Enter,
    Resize,
    Cancel,
    Timeout,
}

fn terminate_requested() -> bool {
    TERMINATE_REQUESTED.load(Ordering::SeqCst)
}

fn take_resize_flag() -> bool {
    RESIZE_REQUESTED.swap(false, Ordering::SeqCst)
}

#[cfg(unix)]
mod imp {
    use super::{take_resize_flag, terminate_requested, KeyEvent, RESIZE_REQUESTED, TERMINATE_REQUESTED};
    use std::io::{self, Read, Write};
    use std::os::unix::io::RawFd;
    use std::sync::atomic::Ordering;

    const STDIN_FD: RawFd = 0;
    const STDOUT_FD: RawFd = 1;
    const TCSANOW: i32 = 0;
    const POLLIN: i16 = 0x0001;

    const SIGHUP: i32 = 1;
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIGWINCH: i32 = 28;

    #[cfg(target_os = "macos")]
    const TIOCGWINSZ: u64 = 0x4008_7468;
    #[cfg(not(target_os = "macos"))]
    const TIOCGWINSZ: u64 = 0x5413;

    extern "C" fn handle_terminate(_sig: i32) {
        TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
    }

    extern "C" fn handle_winch(_sig: i32) {
        RESIZE_REQUESTED.store(true, Ordering::SeqCst);
    }

    #[repr(C, align(8))]
    #[derive(Clone, Copy)]
    struct TermiosBuf([u8; 128]);

    #[repr(C)]
    struct WinSize {
        ws_row: u16,
        ws_col: u16,
        ws_xpixel: u16,
        ws_ypixel: u16,
    }

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    extern "C" {
        fn tcgetattr(fd: i32, termios_p: *mut TermiosBuf) -> i32;
        fn tcsetattr(fd: i32, optional_actions: i32, termios_p: *const TermiosBuf) -> i32;
        fn cfmakeraw(termios_p: *mut TermiosBuf);
        fn ioctl(fd: i32, request: u64, ...) -> i32;
        fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }

    pub fn install_signal_handlers() {
        unsafe {
            signal(SIGINT, handle_terminate);
            signal(SIGTERM, handle_terminate);
            signal(SIGHUP, handle_terminate);
            signal(SIGWINCH, handle_winch);
        }
    }

    pub fn terminal_size() -> (u16, u16) {
        let mut ws = WinSize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { ioctl(STDOUT_FD, TIOCGWINSZ, &mut ws as *mut WinSize) };
        if rc == 0 && ws.ws_col > 0 && ws.ws_row > 0 {
            (ws.ws_col, ws.ws_row)
        } else {
            (80, 24)
        }
    }

    pub struct RawTerminal {
        orig: TermiosBuf,
        active: bool,
    }

    impl RawTerminal {
        pub fn enter() -> io::Result<Self> {
            let mut orig = TermiosBuf([0u8; 128]);
            let rc = unsafe { tcgetattr(STDIN_FD, &mut orig as *mut TermiosBuf) };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
            let mut raw = orig;
            unsafe {
                cfmakeraw(&mut raw as *mut TermiosBuf);
                if tcsetattr(STDIN_FD, TCSANOW, &raw as *const TermiosBuf) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
            let _ = out.flush();

            Ok(Self { orig, active: true })
        }

        pub fn leave(&mut self) {
            if !self.active {
                return;
            }
            self.active = false;
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            unsafe {
                tcsetattr(STDIN_FD, TCSANOW, &self.orig as *const TermiosBuf);
            }
        }
    }

    impl Drop for RawTerminal {
        fn drop(&mut self) {
            self.leave();
        }
    }

    fn poll_stdin(timeout_ms: i32) -> bool {
        let mut pfd = PollFd {
            fd: STDIN_FD,
            events: POLLIN,
            revents: 0,
        };
        let n = unsafe { poll(&mut pfd as *mut PollFd, 1, timeout_ms) };
        n > 0 && (pfd.revents & POLLIN) != 0
    }

    fn read_byte() -> io::Result<Option<u8>> {
        let mut buf = [0u8; 1];
        match io::stdin().read(&mut buf) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(Some(buf[0])),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn read_key_event(timeout_ms: i32) -> io::Result<KeyEvent> {
        if terminate_requested() {
            return Ok(KeyEvent::Cancel);
        }
        if take_resize_flag() {
            return Ok(KeyEvent::Resize);
        }
        if !poll_stdin(timeout_ms) {
            if terminate_requested() {
                return Ok(KeyEvent::Cancel);
            }
            if take_resize_flag() {
                return Ok(KeyEvent::Resize);
            }
            return Ok(KeyEvent::Timeout);
        }

        let Some(b) = read_byte()? else {
            return Ok(KeyEvent::Cancel);
        };

        match b {
            0x03 | 0x07 | 0x04 => Ok(KeyEvent::Cancel), // Ctrl-C, Ctrl-G, Ctrl-D
            0x7f | 0x08 => Ok(KeyEvent::Backspace),
            b'\t' => Ok(KeyEvent::Tab),
            b'\r' | b'\n' => Ok(KeyEvent::Enter),
            0x1b => {
                // Distinguish lone Escape from escape sequences (arrow keys, mouse, etc.)
                if poll_stdin(25) {
                    while poll_stdin(5) {
                        if read_byte()?.is_none() {
                            break;
                        }
                    }
                    Ok(KeyEvent::Timeout)
                } else {
                    Ok(KeyEvent::Escape)
                }
            }
            0x20..=0x7e => Ok(KeyEvent::Char(b as char)),
            _ => Ok(KeyEvent::Timeout),
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::{take_resize_flag, terminate_requested, KeyEvent, TERMINATE_REQUESTED};
    use std::ffi::c_void;
    use std::io::{self, Write};
    use std::sync::atomic::Ordering;

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const WAIT_OBJECT_0: u32 = 0;

    const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    const ENABLE_LINE_INPUT: u32 = 0x0002;
    const ENABLE_ECHO_INPUT: u32 = 0x0004;
    const ENABLE_WINDOW_INPUT: u32 = 0x0008;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    const KEY_EVENT: u16 = 0x0001;
    const WINDOW_BUFFER_SIZE_EVENT: u16 = 0x0004;

    const VK_BACK: u16 = 0x08;
    const VK_TAB: u16 = 0x09;
    const VK_RETURN: u16 = 0x0D;
    const VK_ESCAPE: u16 = 0x1B;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SmallRect {
        left: i16,
        top: i16,
        right: i16,
        bottom: i16,
    }

    #[repr(C)]
    struct ConsoleScreenBufferInfo {
        dw_size: Coord,
        dw_cursor_position: Coord,
        w_attributes: u16,
        sr_window: SmallRect,
        dw_maximum_window_size: Coord,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeyEventRecord {
        b_key_down: i32,
        w_repeat_count: u16,
        w_virtual_key_code: u16,
        w_virtual_scan_code: u16,
        u_char: u16,
        dw_control_key_state: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputEventUnion {
        key_event: KeyEventRecord,
        raw: [u32; 4],
    }

    #[repr(C)]
    struct InputRecord {
        event_type: u16,
        event: InputEventUnion,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn GetConsoleMode(h_console_handle: *mut c_void, lp_mode: *mut u32) -> i32;
        fn SetConsoleMode(h_console_handle: *mut c_void, dw_mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(
            h_console_output: *mut c_void,
            lp_csbi: *mut ConsoleScreenBufferInfo,
        ) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn ReadConsoleInputW(
            h_console_input: *mut c_void,
            lp_buffer: *mut InputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> i32;
        fn SetConsoleCtrlHandler(
            handler_routine: extern "system" fn(u32) -> i32,
            add: i32,
        ) -> i32;
    }

    extern "system" fn ctrl_handler(_ctrl_type: u32) -> i32 {
        TERMINATE_REQUESTED.store(true, Ordering::SeqCst);
        1
    }

    fn is_invalid_handle(h: *mut c_void) -> bool {
        h.is_null() || h == (-1isize as *mut c_void)
    }

    pub fn install_signal_handlers() {
        unsafe {
            SetConsoleCtrlHandler(ctrl_handler, 1);
        }
    }

    pub fn terminal_size() -> (u16, u16) {
        let h_out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if is_invalid_handle(h_out) {
            return (80, 24);
        }
        let mut csbi = ConsoleScreenBufferInfo {
            dw_size: Coord { x: 80, y: 24 },
            dw_cursor_position: Coord { x: 0, y: 0 },
            w_attributes: 0,
            sr_window: SmallRect {
                left: 0,
                top: 0,
                right: 79,
                bottom: 23,
            },
            dw_maximum_window_size: Coord { x: 80, y: 24 },
        };
        let ok = unsafe { GetConsoleScreenBufferInfo(h_out, &mut csbi as *mut _) };
        if ok != 0 {
            let cols = (csbi.sr_window.right - csbi.sr_window.left + 1).max(1) as u16;
            let rows = (csbi.sr_window.bottom - csbi.sr_window.top + 1).max(1) as u16;
            (cols, rows)
        } else {
            (80, 24)
        }
    }

    pub struct RawTerminal {
        h_in: *mut c_void,
        h_out: *mut c_void,
        orig_in_mode: u32,
        orig_out_mode: u32,
        restore_out: bool,
        active: bool,
    }

    impl RawTerminal {
        pub fn enter() -> io::Result<Self> {
            let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
            let h_out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
            if is_invalid_handle(h_in) || is_invalid_handle(h_out) {
                return Err(io::Error::last_os_error());
            }

            let mut orig_in_mode = 0u32;
            if unsafe { GetConsoleMode(h_in, &mut orig_in_mode as *mut u32) } == 0 {
                return Err(io::Error::last_os_error());
            }

            let raw_in = (orig_in_mode
                & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_WINDOW_INPUT;
            if unsafe { SetConsoleMode(h_in, raw_in) } == 0 {
                return Err(io::Error::last_os_error());
            }

            let mut orig_out_mode = 0u32;
            let mut restore_out = false;
            if unsafe { GetConsoleMode(h_out, &mut orig_out_mode as *mut u32) } != 0 {
                if (orig_out_mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING) == 0 {
                    let _ = unsafe {
                        SetConsoleMode(h_out, orig_out_mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING)
                    };
                    restore_out = true;
                }
            }

            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
            let _ = out.flush();

            Ok(Self {
                h_in,
                h_out,
                orig_in_mode,
                orig_out_mode,
                restore_out,
                active: true,
            })
        }

        pub fn leave(&mut self) {
            if !self.active {
                return;
            }
            self.active = false;
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            unsafe {
                SetConsoleMode(self.h_in, self.orig_in_mode);
                if self.restore_out {
                    SetConsoleMode(self.h_out, self.orig_out_mode);
                }
            }
        }
    }

    impl Drop for RawTerminal {
        fn drop(&mut self) {
            self.leave();
        }
    }

    pub fn read_key_event(timeout_ms: i32) -> io::Result<KeyEvent> {
        if terminate_requested() {
            return Ok(KeyEvent::Cancel);
        }
        if take_resize_flag() {
            return Ok(KeyEvent::Resize);
        }

        let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if is_invalid_handle(h_in) {
            return Err(io::Error::last_os_error());
        }

        let wait_ms = timeout_ms.max(0) as u32;
        if unsafe { WaitForSingleObject(h_in, wait_ms) } != WAIT_OBJECT_0 {
            if terminate_requested() {
                return Ok(KeyEvent::Cancel);
            }
            return Ok(KeyEvent::Timeout);
        }

        let mut rec = InputRecord {
            event_type: 0,
            event: InputEventUnion { raw: [0; 4] },
        };
        let mut read_count = 0u32;
        if unsafe { ReadConsoleInputW(h_in, &mut rec as *mut _, 1, &mut read_count as *mut u32) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        if read_count == 0 {
            return Ok(KeyEvent::Timeout);
        }

        match rec.event_type {
            WINDOW_BUFFER_SIZE_EVENT => Ok(KeyEvent::Resize),
            KEY_EVENT => {
                let ke = unsafe { rec.event.key_event };
                if ke.b_key_down == 0 {
                    return Ok(KeyEvent::Timeout);
                }
                match ke.w_virtual_key_code {
                    VK_ESCAPE => return Ok(KeyEvent::Escape),
                    VK_BACK => return Ok(KeyEvent::Backspace),
                    VK_TAB => return Ok(KeyEvent::Tab),
                    VK_RETURN => return Ok(KeyEvent::Enter),
                    _ => {}
                }
                match ke.u_char {
                    0x03 | 0x04 | 0x07 => Ok(KeyEvent::Cancel), // Ctrl-C, Ctrl-D, Ctrl-G
                    0x20..=0x7e => Ok(KeyEvent::Char(ke.u_char as u8 as char)),
                    _ => Ok(KeyEvent::Timeout),
                }
            }
            _ => Ok(KeyEvent::Timeout),
        }
    }
}

pub use imp::{install_signal_handlers, read_key_event, terminal_size, RawTerminal};
