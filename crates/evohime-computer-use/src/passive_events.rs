//! Scoped, read-only Windows notifications. No input or control values are collected.
use evohime_service_contract::ServiceContractError;
use serde_json::Value;

#[cfg(not(windows))]
pub(crate) fn invoke(_: Value) -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "Windows notifications unavailable",
    ))
}

#[cfg(windows)]
pub(crate) use platform::invoke;

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::{window_target::WindowTarget, windows_observation::revalidate_target};
    use serde_json::json;
    use std::{
        cell::RefCell,
        collections::HashSet,
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc, Arc, Mutex, OnceLock,
        },
        thread,
        time::Duration,
    };
    use windows_sys::Win32::{
        Foundation::{HMODULE, HWND},
        System::Threading::{
            GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
            WindowsAndMessaging::{
                GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId,
                PeekMessageW, PostThreadMessageW, EVENT_OBJECT_FOCUS, EVENT_OBJECT_HIDE,
                EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_OBJECT_STATECHANGE,
                EVENT_SYSTEM_FOREGROUND, GA_ROOT, GA_ROOTOWNER, MSG, PM_NOREMOVE,
                WINEVENT_OUTOFCONTEXT, WM_QUIT,
            },
        },
    };

    struct Context {
        targets: Vec<(usize, u32)>,
        sender: mpsc::SyncSender<Value>,
        dropped: Arc<AtomicU64>,
        switches: bool,
        inside: bool,
        foreground: usize,
        excluded: HashSet<usize>,
    }

    thread_local! {
        static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
    }

    struct Worker {
        thread_id: u32,
        join: thread::JoinHandle<()>,
        receiver: mpsc::Receiver<Value>,
        dropped: Arc<AtomicU64>,
    }

    fn worker() -> &'static Mutex<Option<Worker>> {
        static WORKER: OnceLock<Mutex<Option<Worker>>> = OnceLock::new();
        WORKER.get_or_init(|| Mutex::new(None))
    }

    fn route(
        ctx: &mut Context,
        event: u32,
        hwnd: usize,
        root: usize,
        top: usize,
        pid: u32,
    ) -> Option<(Option<usize>, &'static str)> {
        let excluded = ctx.excluded.contains(&top) || ctx.excluded.contains(&root);
        let exact = ctx
            .targets
            .iter()
            .position(|(handle, p)| *p == pid && (*handle == hwnd || *handle == root));
        let index = if excluded {
            None
        } else {
            exact.or_else(|| {
                if ctx.switches && (event == EVENT_SYSTEM_FOREGROUND || ctx.foreground == top) {
                    ctx.targets.iter().position(|(_, p)| *p == pid)
                } else {
                    None
                }
            })
        };
        if excluded && event != EVENT_SYSTEM_FOREGROUND {
            return None;
        }
        if ctx.switches && event != EVENT_SYSTEM_FOREGROUND && ctx.foreground != top {
            return None;
        }
        let kind = match (event, index) {
            (EVENT_SYSTEM_FOREGROUND, Some(_)) => {
                ctx.inside = true;
                ctx.foreground = top;
                "foreground"
            }
            (EVENT_SYSTEM_FOREGROUND, None) if ctx.switches && ctx.inside => {
                ctx.inside = false;
                "scope_left"
            }
            (_, None) => return None,
            (EVENT_OBJECT_SHOW, _) => "shown",
            (EVENT_OBJECT_HIDE, _) => "hidden",
            (EVENT_OBJECT_NAMECHANGE, _) => "changed",
            (EVENT_OBJECT_STATECHANGE, _) => "state",
            (EVENT_OBJECT_FOCUS, _) => "focus",
            _ => return None,
        };
        if ctx.switches && !ctx.inside && kind != "scope_left" {
            return None;
        }
        Some((if kind == "scope_left" { None } else { index }, kind))
    }

    unsafe extern "system" fn callback(
        _: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        object: i32,
        _: i32,
        _: u32,
        _: u32,
    ) {
        if hwnd.is_null() || (event != EVENT_SYSTEM_FOREGROUND && object != 0 && object != -4) {
            return;
        }
        CONTEXT.with(|slot| {
            let Ok(mut slot) = slot.try_borrow_mut() else {
                return;
            };
            let Some(ctx) = slot.as_mut() else {
                return;
            };
            let root = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
            let top = unsafe { GetAncestor(hwnd, GA_ROOT) };
            let top = if top.is_null() { hwnd } else { top };
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
            }
            let Some((target, kind)) =
                route(ctx, event, hwnd as usize, root as usize, top as usize, pid)
            else {
                return;
            };
            let handle = target.map(|_| format!("{:x}", top as usize));
            if ctx
                .sender
                .try_send(json!({"kind":kind,"target":target,"hwnd":handle}))
                .is_err()
            {
                ctx.dropped.fetch_add(1, Ordering::Relaxed);
            }
        });
    }

    fn stop(slot: &mut Option<Worker>) {
        if let Some(w) = slot.take() {
            unsafe {
                PostThreadMessageW(w.thread_id, WM_QUIT, 0, 0);
            }
            let _ = w.join.join();
        }
    }

    pub(crate) fn invoke(payload: Value) -> Result<Value, ServiceContractError> {
        let invalid = || ServiceContractError::invalid_input("invalid passive observation request");
        if payload["operation"] == "list" {
            let candidates = crate::windows_observation::window_candidates()?;
            let active = unsafe { GetForegroundWindow() } as usize;
            let mut windows = Vec::new();
            for candidate in candidates["windows"].as_array().into_iter().flatten() {
                let Some(pid) = candidate["pid"]
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                else {
                    continue;
                };
                let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if handle.is_null() {
                    continue;
                }
                let mut buffer = [0u16; 1024];
                let mut length = buffer.len() as u32;
                let ok = unsafe {
                    QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length)
                };
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(handle);
                }
                if ok == 0 {
                    continue;
                }
                let path = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())]);
                let app = std::path::Path::new(&path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("process");
                let mut target = candidate.clone();
                let title = target
                    .as_object_mut()
                    .and_then(|o| o.remove("title"))
                    .unwrap_or(Value::Null);
                let foreground = target["hwnd"]
                    .as_str()
                    .and_then(|id| usize::from_str_radix(id, 16).ok())
                    .is_some_and(|id| id != 0 && id == active);
                windows
                    .push(json!({"target":target,"app":app,"title":title,"foreground":foreground}));
            }
            return Ok(json!({"windows":windows,"truncated":candidates["truncated"]}));
        }
        let mut slot = worker()
            .lock()
            .map_err(|_| ServiceContractError::unavailable("observer unavailable"))?;
        match payload["operation"].as_str() {
            Some("stop") => {
                stop(&mut slot);
                Ok(json!({"status":"stopped"}))
            }
            Some("poll") => {
                let w = slot
                    .as_ref()
                    .ok_or_else(|| ServiceContractError::unavailable("observer not started"))?;
                let events: Vec<_> = w.receiver.try_iter().take(256).collect();
                Ok(json!({"events":events,"dropped":w.dropped.swap(0, Ordering::Relaxed)}))
            }
            Some("start") => {
                let values = payload["targets"]
                    .as_array()
                    .filter(|v| !v.is_empty() && v.len() <= 16)
                    .ok_or_else(invalid)?;
                let mode = payload["mode"]
                    .as_str()
                    .filter(|v| matches!(*v, "one" | "multiple" | "switches"))
                    .ok_or_else(invalid)?;
                if mode == "one" && values.len() != 1 {
                    return Err(invalid());
                }
                let mut targets = Vec::new();
                for value in values {
                    let t = WindowTarget::parse(value.clone())?;
                    revalidate_target(&t)?;
                    targets.push((t.handle(), t.pid));
                }
                if targets.iter().collect::<HashSet<_>>().len() != targets.len() {
                    return Err(invalid());
                }
                let excluded: HashSet<usize> = payload["excluded"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().and_then(|s| usize::from_str_radix(s, 16).ok()))
                    .collect();
                stop(&mut slot);
                let (sender, receiver) = mpsc::sync_channel(256);
                let (ready_tx, ready_rx) = mpsc::sync_channel(1);
                let dropped = Arc::new(AtomicU64::new(0));
                let worker_dropped = Arc::clone(&dropped);
                let switches = mode == "switches";
                let join = thread::spawn(move || {
                    let mut msg = MSG::default();
                    unsafe {
                        PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                    }
                    let foreground = unsafe { GetForegroundWindow() } as usize;
                    let inside = targets.iter().any(|(h, _)| *h == foreground);
                    let pids: HashSet<_> = targets.iter().map(|(_, pid)| *pid).collect();
                    CONTEXT.with(|c| {
                        *c.borrow_mut() = Some(Context {
                            targets,
                            sender,
                            dropped: worker_dropped,
                            switches,
                            inside,
                            foreground,
                            excluded,
                        })
                    });
                    let mut hooks = Vec::new();
                    let mut add = |event, pid| {
                        let hook = unsafe {
                            SetWinEventHook(
                                event,
                                event,
                                std::ptr::null_mut::<std::ffi::c_void>() as HMODULE,
                                Some(callback),
                                pid,
                                0,
                                WINEVENT_OUTOFCONTEXT,
                            )
                        };
                        if !hook.is_null() {
                            hooks.push(hook);
                            true
                        } else {
                            false
                        }
                    };
                    let mut ok = add(EVENT_SYSTEM_FOREGROUND, 0);
                    for pid in pids {
                        for event in [
                            EVENT_OBJECT_SHOW,
                            EVENT_OBJECT_HIDE,
                            EVENT_OBJECT_NAMECHANGE,
                            EVENT_OBJECT_STATECHANGE,
                            EVENT_OBJECT_FOCUS,
                        ] {
                            ok &= add(event, pid);
                        }
                    }
                    if ready_tx
                        .send(if ok {
                            Some(unsafe { GetCurrentThreadId() })
                        } else {
                            None
                        })
                        .is_err()
                    {
                        ok = false;
                    }
                    if ok {
                        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {}
                    }
                    for hook in hooks {
                        unsafe {
                            UnhookWinEvent(hook);
                        }
                    }
                    CONTEXT.with(|c| *c.borrow_mut() = None);
                });
                let ready = ready_rx.recv_timeout(Duration::from_secs(5)).ok().flatten();
                drop(ready_rx);
                let Some(thread_id) = ready else {
                    let _ = join.join();
                    return Err(ServiceContractError::unavailable(
                        "window notifications unavailable",
                    ));
                };
                *slot = Some(Worker {
                    thread_id,
                    join,
                    receiver,
                    dropped,
                });
                Ok(json!({"status":"started"}))
            }
            _ => Err(invalid()),
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn switches_between_allowed_processes_and_excludes_other_windows() {
            let (sender, _) = mpsc::sync_channel(1);
            let mut ctx = Context {
                targets: vec![(10, 100), (20, 200)],
                sender,
                dropped: Arc::new(AtomicU64::new(0)),
                switches: true,
                inside: false,
                foreground: 0,
                excluded: HashSet::from([30]),
            };
            assert_eq!(
                route(&mut ctx, EVENT_SYSTEM_FOREGROUND, 10, 10, 10, 100),
                Some((Some(0), "foreground"))
            );
            assert_eq!(
                route(&mut ctx, EVENT_SYSTEM_FOREGROUND, 21, 21, 21, 200),
                Some((Some(1), "foreground"))
            );
            assert_eq!(
                route(&mut ctx, EVENT_OBJECT_STATECHANGE, 21, 21, 21, 200),
                Some((Some(1), "state"))
            );
            assert_eq!(
                route(&mut ctx, EVENT_SYSTEM_FOREGROUND, 30, 30, 30, 100),
                Some((None, "scope_left"))
            );
            assert_eq!(route(&mut ctx, EVENT_OBJECT_SHOW, 30, 30, 30, 100), None);
            assert_eq!(route(&mut ctx, EVENT_OBJECT_SHOW, 21, 21, 21, 200), None);
            assert_eq!(
                route(&mut ctx, EVENT_SYSTEM_FOREGROUND, 40, 40, 40, 400),
                None
            );
        }
    }
}
