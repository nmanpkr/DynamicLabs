//! A process-owned Windows power request, independent of UI/worker thread identity.
//! Dropping the handle releases it; no power-plan settings are changed.
#[derive(Default)]
pub struct Inhibitor {
    request: Option<Request>,
    attempted: bool,
    pub error: String,
}
impl Inhibitor {
    pub fn active(&self) -> bool { self.request.is_some() }
    pub fn update(&mut self, enabled: bool, rendering: bool) {
        if !enabled || !rendering {
            self.request = None;
            self.attempted = false;
            self.error.clear();
        } else if !self.attempted {
            self.attempted = true;
            match Request::new() {
                Ok(request) => { self.request = Some(request); self.error.clear(); }
                Err(error) => self.error = error,
            }
        }
    }
}
#[cfg(windows)]
struct Request(isize);
#[cfg(windows)]
mod windows {
    use super::Request;
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Detailed { module: isize, id: u32, count: u32, strings: *const *const u16 }
    #[repr(C)]
    union Reason { simple: *const u16, detailed: Detailed }
    #[repr(C)]
    struct Context { version: u32, flags: u32, reason: Reason }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn PowerCreateRequest(context: *const Context) -> isize;
        fn PowerSetRequest(handle: isize, kind: i32) -> i32;
        fn PowerClearRequest(handle: isize, kind: i32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    const SYSTEM_REQUIRED: i32 = 1;
    impl Request {
        pub fn new() -> Result<Self, String> {
            let reason: Vec<u16> = "Dynamics Laboratory: rendering or encoding saved frames".encode_utf16().chain(Some(0)).collect();
            let context = Context { version: 0, flags: 1, reason: Reason { simple: reason.as_ptr() } };
            // Windows reads/copies the reason during this call; the string lives through it.
            let handle = unsafe { PowerCreateRequest(&context) };
            if handle == -1 || handle == 0 { return Err(std::io::Error::last_os_error().to_string()); }
            if unsafe { PowerSetRequest(handle, SYSTEM_REQUIRED) } == 0 {
                let error = std::io::Error::last_os_error().to_string();
                unsafe { CloseHandle(handle); }
                return Err(error);
            }
            Ok(Self(handle))
        }
    }
    impl Drop for Request {
        fn drop(&mut self) {
            unsafe { PowerClearRequest(self.0, SYSTEM_REQUIRED); CloseHandle(self.0); }
        }
    }
}
#[cfg(not(windows))]
struct Request;
#[cfg(not(windows))]
impl Request {
    fn new() -> Result<Self, String> { Err("Keep awake is currently supported on Windows".into()) }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_and_disabled_do_not_hold_requests() {
        let mut guard = Inhibitor::default();
        guard.update(true, false); assert!(!guard.active());
        guard.update(false, true); assert!(!guard.active());
    }
    #[test]
    #[cfg(windows)]
    fn live_toggle_and_job_completion_release_the_os_request() {
        let mut guard = Inhibitor::default();
        for _ in 0..3 {
            guard.update(true, true); assert!(guard.active(), "{}", guard.error);
            guard.update(true, true); assert!(guard.active());
            guard.update(false, true); assert!(!guard.active());
        }
        guard.update(true, true); assert!(guard.active());
        guard.update(true, false); assert!(!guard.active());
    }
}
