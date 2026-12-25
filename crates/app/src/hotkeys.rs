use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Duration;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY,
};

pub type Key = (u32, u32);

pub const STOP_KEY: Key = (0x08, 2 | 4);

pub struct Hotkeys {
    thread: u32,
    requests: Sender<Vec<Key>>,
    taken: Receiver<Vec<Key>>,
}

impl Hotkeys {
    pub fn start(mut action: impl FnMut(Key) + Send + 'static) -> Hotkeys {
        let (requests, wanted) = channel::<Vec<Key>>();
        let (reply, taken) = channel();
        let (ready, started) = channel();
        std::thread::spawn(move || unsafe {
            let none = std::ptr::null_mut();
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, none, 0, 0, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            let mut active: Vec<Key> = Vec::new();
            while GetMessageW(&mut msg, none, 0, 0) > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        if let Some(key) = active.get(msg.wParam) {
                            action(*key);
                        }
                    }
                    WM_APP => {
                        while let Ok(keys) = wanted.try_recv() {
                            for id in 0..active.len() {
                                UnregisterHotKey(none, id as i32);
                            }
                            active = keys;
                            let failed = |(id, &(key, mods)): (usize, &Key)| {
                                (RegisterHotKey(none, id as i32, mods | MOD_NOREPEAT, key) == 0).then_some((key, mods))
                            };
                            let _ = reply.send(active.iter().enumerate().filter_map(failed).collect());
                        }
                    }
                    _ => {}
                }
            }
        });
        Hotkeys { thread: started.recv().unwrap_or(0), requests, taken }
    }

    pub fn set(&self, keys: Vec<Key>) -> Vec<Key> {
        while self.taken.try_recv().is_ok() {}
        let _ = self.requests.send(keys);
        unsafe { PostThreadMessageW(self.thread, WM_APP, 0, 0) };
        self.taken.recv_timeout(Duration::from_secs(1)).unwrap_or_default()
    }
}

pub fn pressed() -> Option<Key> {
    let down = |vk: u32| unsafe { GetKeyState(vk as i32) } < 0;
    let mods = [(0x12, 1), (0x11, 2), (0x10, 4), (0x5B, 8), (0x5C, 8)];
    let mods = mods.iter().filter(|(vk, _)| down(*vk)).fold(0, |all, (_, bit)| all | bit);
    let modifier = |vk: &u32| matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xA5);
    (0x08..0xFF).filter(|vk| !modifier(vk)).find(|vk| down(*vk)).map(|vk| (vk, mods))
}

pub fn works_alone(key: u32) -> bool {
    matches!(key, 0x13 | 0x2D | 0x60..=0x6F | 0x70..=0x87 | 0xA6..=0xB7)
}
