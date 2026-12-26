use oxypad_link::wide;
use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::mpsc::channel;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "OxypadTray";
const CLICKED: u32 = WM_APP;
const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
const OPEN: usize = 1;
const QUIT: usize = 2;

static ICON_SHOWN: AtomicBool = AtomicBool::new(false);
static QUITTING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static MAIN: Cell<HWND> = const { Cell::new(null_mut()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

pub struct Tray {
    window: isize,
}

impl Tray {
    /// Adds the tray icon that controls the window `main`.
    pub fn start(main: isize) -> Option<Tray> {
        let (ready, started) = channel();
        std::thread::spawn(move || unsafe {
            MAIN.set(main as HWND);
            // Explorer broadcasts this when it restarts and has lost every icon.
            TASKBAR_CREATED.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
            let class = wide(CLASS);
            let instance = GetModuleHandleW(null());
            let mut info: WNDCLASSW = std::mem::zeroed();
            info.lpfnWndProc = Some(procedure);
            info.hInstance = instance;
            info.lpszClassName = class.as_ptr();
            RegisterClassW(&info);
            // Not a message-only window: those miss broadcasts.
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW, class.as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), instance, null(),
            );
            if !window.is_null() {
                add_icon(window);
            }
            let _ = ready.send(window as isize);
            if window.is_null() {
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
        started.recv().ok().filter(|w| *w != 0).map(|window| Tray { window })
    }

    /// Hides the main window. False when it should close instead: the user chose Quit, or there is no icon to
    /// bring the window back with.
    pub fn hide(&self) -> bool {
        !QUITTING.load(Acquire)
            && ICON_SHOWN.load(Acquire)
            && unsafe { PostMessageW(self.window as HWND, HIDE, 0, 0) } != 0
    }
}

/// Shows the window of an Oxypad that is already running. False if there is none.
pub fn show_running() -> bool {
    unsafe {
        let window = FindWindowW(wide(CLASS).as_ptr(), null());
        if window.is_null() {
            return false;
        }
        let mut process = 0;
        GetWindowThreadProcessId(window, &mut process);
        AllowSetForegroundWindow(process);
        PostMessageW(window, SHOW, 0, 0) != 0
    }
}

unsafe fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = std::mem::zeroed();
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = 1;
    data
}

unsafe fn add_icon(window: HWND) {
    let mut data = icon_data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = CLICKED;
    let (width, height) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
    // Icon 1 is the one build.rs embeds.
    data.hIcon = LoadImageW(GetModuleHandleW(null()), 1 as _, IMAGE_ICON, width, height, LR_SHARED) as _;
    for (to, from) in data.szTip.iter_mut().zip(wide("Oxypad")) {
        *to = from;
    }
    ICON_SHOWN.store(Shell_NotifyIconW(NIM_ADD, &data) != 0, Release);
}

unsafe fn show_main() {
    let main = MAIN.get();
    let command = if IsIconic(main) != 0 { SW_RESTORE } else { SW_SHOW };
    ShowWindowAsync(main, command);
    SetForegroundWindow(main);
}

unsafe fn quit(window: HWND) {
    QUITTING.store(true, Release);
    Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
    PostMessageW(MAIN.get(), WM_CLOSE, 0, 0);
}

unsafe fn menu(window: HWND) {
    let menu = CreatePopupMenu();
    AppendMenuW(menu, MF_STRING, OPEN, wide("Open Oxypad").as_ptr());
    AppendMenuW(menu, MF_STRING, QUIT, wide("Quit").as_ptr());
    SetMenuDefaultItem(menu, OPEN as u32, 0);
    let mut at = POINT { x: 0, y: 0 };
    GetCursorPos(&mut at);
    // Without this the menu stays open when the user clicks elsewhere.
    SetForegroundWindow(window);
    let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, 0, window, null());
    DestroyMenu(menu);
    match chosen as usize {
        OPEN => show_main(),
        QUIT => quit(window),
        _ => {}
    }
}

unsafe extern "system" fn procedure(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        CLICKED => match lparam as u32 {
            WM_LBUTTONUP => show_main(),
            WM_RBUTTONUP => menu(window),
            _ => {}
        },
        SHOW => show_main(),
        HIDE => {
            ShowWindowAsync(MAIN.get(), SW_HIDE);
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.get() => {
            add_icon(window);
            if !ICON_SHOWN.load(Acquire) {
                show_main();
            }
        }
        _ => return DefWindowProcW(window, msg, wparam, lparam),
    }
    0
}
