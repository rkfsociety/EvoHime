//! A click-through, action-scoped Windows control indicator.
//!
//! The signed native action path owns this guard. Observation, model thinking,
//! approval waiting and file verification never create an indicator.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    label: bool,
}

fn monitor_segments(left: i32, top: i32, right: i32, bottom: i32) -> Option<[Segment; 5]> {
    let width = right.checked_sub(left)?;
    let height = bottom.checked_sub(top)?;
    if width < 100 || height < 60 {
        return None;
    }
    let thickness = 3;
    let label_width = width.min(340);
    let label_height = 30;
    Some([
        Segment {
            x: left,
            y: top,
            width,
            height: thickness,
            label: false,
        },
        Segment {
            x: left,
            y: bottom - thickness,
            width,
            height: thickness,
            label: false,
        },
        Segment {
            x: left,
            y: top + thickness,
            width: thickness,
            height: height - 2 * thickness,
            label: false,
        },
        Segment {
            x: right - thickness,
            y: top + thickness,
            width: thickness,
            height: height - 2 * thickness,
            label: false,
        },
        Segment {
            x: left + (width - label_width) / 2,
            y: top + thickness,
            width: label_width,
            height: label_height,
            label: true,
        },
    ])
}

/// Only native effect operations may own the visual indicator.
pub(crate) fn action_requires_indicator(operation: &str) -> bool {
    matches!(
        operation,
        "activate"
            | "left"
            | "right"
            | "enter"
            | "type"
            | "type_document"
            | "save_as_document"
            | "hover"
            | "click"
            | "drag"
    )
}

#[cfg(windows)]
pub(crate) use native::ControlIndicator;

#[cfg(windows)]
mod native {
    use super::*;
    use evohime_service_contract::ServiceContractError as Error;
    use std::{
        ptr::null_mut,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc, OnceLock,
        },
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    };

    const START_TIMEOUT: Duration = Duration::from_millis(500);
    const FRAME_POLL: Duration = Duration::from_millis(16);
    // A one-frame native action should still have a visible lead-in. The
    // action path revalidates the signed target and foreground after this.
    const WARNING_TIME: Duration = Duration::from_millis(180);
    const LABEL: &str = "Ева управляет ПК · Eva controls PC";

    fn unavailable() -> Error {
        Error::unavailable("desktop_control_indicator_unavailable")
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wp: WPARAM,
        lp: LPARAM,
    ) -> LRESULT {
        match message {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let mut rect = RECT::default();
                // SAFETY: the OS owns hwnd; the paint struct, rectangle and
                // text buffers are valid for these synchronous GDI calls.
                unsafe {
                    let dc = BeginPaint(hwnd, &mut paint);
                    if !dc.is_null() && GetClientRect(hwnd, &mut rect) != 0 {
                        let label = GetWindowTextLengthW(hwnd) > 0;
                        // COLORREF is 0x00BBGGRR: muted violet badge, bright
                        // lavender frame, high contrast white fixed label.
                        let brush = CreateSolidBrush(if label { 0x00774247 } else { 0x00eb9cba });
                        if !brush.is_null() {
                            FillRect(dc, &rect, brush);
                            DeleteObject(brush);
                        }
                        if label {
                            let text = wide(LABEL);
                            let font = GetStockObject(DEFAULT_GUI_FONT);
                            let old = SelectObject(dc, font);
                            SetTextColor(dc, 0x00ffffff);
                            SetBkMode(dc, TRANSPARENT as i32);
                            DrawTextW(
                                dc,
                                text.as_ptr(),
                                -1,
                                &mut rect,
                                DT_CENTER
                                    | DT_SINGLELINE
                                    | DT_VCENTER
                                    | DT_NOPREFIX
                                    | DT_END_ELLIPSIS,
                            );
                            if !old.is_null() {
                                SelectObject(dc, old);
                            }
                        }
                    }
                    EndPaint(hwnd, &paint);
                }
                0
            }
            // SAFETY: forward unhandled message arguments unchanged.
            _ => unsafe { DefWindowProcW(hwnd, message, wp, lp) },
        }
    }

    struct Windows(Vec<HWND>);
    impl Drop for Windows {
        fn drop(&mut self) {
            for hwnd in self.0.drain(..) {
                // SAFETY: these handles were created by this same UI thread.
                unsafe { DestroyWindow(hwnd) };
            }
        }
    }

    fn render(segments: [Segment; 5], stop: &AtomicBool) -> Result<Windows, Error> {
        let class = wide("EvoHimeControlIndicator");
        let label = wide(LABEL);
        let empty = [0u16];
        // SAFETY: register a fixed local window class and use only owned
        // NUL-terminated strings. No hooks, input, or foreground activation.
        let instance = unsafe { GetModuleHandleW(null_mut()) };
        if instance.is_null() {
            return Err(unavailable());
        }
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        if !*REGISTERED.get_or_init(|| unsafe {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..Default::default()
            }) != 0
        }) {
            return Err(unavailable());
        }
        let mut windows = Windows(Vec::with_capacity(segments.len()));
        for segment in segments {
            if stop.load(Ordering::Acquire) {
                return Err(unavailable());
            }
            let title = if segment.label {
                label.as_ptr()
            } else {
                empty.as_ptr()
            };
            // WS_DISABLED makes native WindowFromPoint ignore the overlays;
            // layered + transparent also makes their visible pixels click-through.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_TOPMOST,
                    class.as_ptr(),
                    title,
                    WS_POPUP | WS_DISABLED,
                    segment.x,
                    segment.y,
                    segment.width,
                    segment.height,
                    null_mut(),
                    null_mut(),
                    instance,
                    null_mut(),
                )
            };
            if hwnd.is_null() {
                return Err(unavailable());
            }
            windows.0.push(hwnd);
            if unsafe {
                SetLayeredWindowAttributes(hwnd, 0, 245, LWA_ALPHA) == 0
                    || SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        segment.x,
                        segment.y,
                        segment.width,
                        segment.height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ) == 0
            } {
                return Err(unavailable());
            }
            unsafe { UpdateWindow(hwnd) };
        }
        Ok(windows)
    }

    pub(crate) struct ControlIndicator {
        stop: Arc<AtomicBool>,
        done: mpsc::Receiver<()>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl ControlIndicator {
        /// Starts on the display containing the already validated native target.
        /// Failure is returned before changing the target; the caller must not
        /// dispatch input when the indicator cannot be established.
        pub(crate) fn begin(hwnd: HWND) -> Result<Self, Error> {
            let mut monitor = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: monitor info is a sized, writable local structure.
            if unsafe {
                GetMonitorInfoW(
                    MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                    &mut monitor,
                )
            } == 0
            {
                return Err(unavailable());
            }
            let rect = monitor.rcMonitor;
            let segments = monitor_segments(rect.left, rect.top, rect.right, rect.bottom)
                .ok_or_else(unavailable)?;
            let stop = Arc::new(AtomicBool::new(false));
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let (done_tx, done) = mpsc::sync_channel(1);
            let thread_stop = stop.clone();
            let worker = thread::Builder::new()
                .name("evohime-control-indicator".into())
                .spawn(move || {
                    let windows = render(segments, &thread_stop);
                    let ready = windows.is_ok() && !thread_stop.load(Ordering::Acquire);
                    let _ = ready_tx.send(ready);
                    if let Ok(windows) = windows {
                        if ready {
                            let mut msg = MSG::default();
                            while !thread_stop.load(Ordering::Acquire) {
                                // Pump only this private UI thread. No system-wide hooks.
                                unsafe {
                                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                                        TranslateMessage(&msg);
                                        DispatchMessageW(&msg);
                                    }
                                }
                                thread::sleep(FRAME_POLL);
                            }
                        }
                        drop(windows);
                    }
                    let _ = done_tx.send(());
                })
                .map_err(|_| unavailable())?;
            let guard = Self {
                stop,
                done,
                worker: Some(worker),
            };
            if ready_rx.recv_timeout(START_TIMEOUT) != Ok(true) {
                return Err(unavailable());
            }
            let start = Instant::now();
            while start.elapsed() < WARNING_TIME {
                thread::sleep(FRAME_POLL);
            }
            Ok(guard)
        }
    }

    impl Drop for ControlIndicator {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            // Bound shutdown even if Windows itself is stuck. On process exit
            // Windows destroys all five private windows automatically.
            if let (Ok(()), Some(worker)) =
                (self.done.recv_timeout(START_TIMEOUT), self.worker.take())
            {
                let _ = worker.join();
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn dropping_indicator_requests_worker_shutdown_without_ui() {
            let stop = Arc::new(AtomicBool::new(false));
            let (done_tx, done) = mpsc::sync_channel(1);
            let worker_stop = stop.clone();
            let worker = thread::spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    thread::sleep(FRAME_POLL);
                }
                let _ = done_tx.send(());
            });
            drop(ControlIndicator {
                stop: stop.clone(),
                done,
                worker: Some(worker),
            });
            assert!(stop.load(Ordering::Acquire));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_and_unknown_operations_do_not_start_control_indicator() {
        for op in ["verify_document_file", "snapshot", "observe", "unknown"] {
            assert!(!action_requires_indicator(op));
        }
        for op in [
            "activate",
            "left",
            "right",
            "enter",
            "type",
            "type_document",
            "save_as_document",
            "hover",
            "click",
            "drag",
        ] {
            assert!(action_requires_indicator(op));
        }
    }

    #[test]
    fn frame_is_confined_to_target_monitor_including_negative_coordinates() {
        let frame = monitor_segments(-1920, -180, 0, 900).unwrap();
        assert_eq!(frame.iter().filter(|part| part.label).count(), 1);
        for part in frame {
            assert!(part.x >= -1920 && part.y >= -180);
            assert!(part.x + part.width <= 0 && part.y + part.height <= 900);
            assert!(part.width > 0 && part.height > 0);
        }
        assert_eq!(frame[0].height, 3);
        assert_eq!(frame[2].width, 3);
        assert_eq!(frame[4].x, -1130);
    }

    #[test]
    fn rejects_invalid_and_overflowing_monitor_geometry() {
        assert!(monitor_segments(0, 0, 0, 100).is_none());
        assert!(monitor_segments(0, 0, 100, 30).is_none());
        assert!(monitor_segments(i32::MIN, 0, i32::MAX, 100).is_none());
    }
}
