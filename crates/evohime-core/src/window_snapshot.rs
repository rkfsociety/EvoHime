//! Task-local image transfer. Never place pixels in a tool result or the chat journal.
use evohime_model_gateway::providers::ChatImage;
use serde_json::Value;

pub(crate) fn requested_operation(prompt: &str, tool: &str, input: &Value) -> bool {
    if !requested_app(prompt, input) {
        return false;
    }
    let text = prompt.to_lowercase();
    let has = |markers: &[&str]| markers.iter().any(|m| text.contains(m));
    let interactive = has(&[
        "управлени",
        "интерфейс",
        "нарисуй",
        "напечатай",
        "введи",
        "перемести",
        "поставь окно",
        "управляй",
        "нажми",
        "мышью",
        "клавиатур",
        "кликни",
        "переключи",
        "размести",
        "click ",
        "type ",
        "draw ",
        "control ",
        "move ",
        "switch to ",
    ]);
    match tool {
        "app_snapshot" => {
            !has(&[
                "без снимков",
                "без скриншотов",
                "не отправляй",
                "не передавай",
                "no screenshots",
                "do not send",
            ]) && (interactive
                || has(&[
                    "снимок",
                    "скриншот",
                    "визуально",
                    "покажи окно",
                    "screenshot",
                ]))
        }
        "app_control" => {
            interactive
                && !has(&[
                    "только наблюдай",
                    "не управляй",
                    "только чтение",
                    "read only",
                    "read-only",
                ])
        }
        _ => false,
    }
}

fn requested_app(prompt: &str, input: &Value) -> bool {
    let Some(app) = input["app"].as_str() else {
        return false;
    };
    let name = app.to_lowercase();
    let text = prompt.to_lowercase();
    let mut words = text.split(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-');
    let aliases: &[&str] = match name.as_str() {
        "notepad" => &["блокнот", "блокноте", "блокнота", "блокнотом"],
        "mspaint" | "paint" => &["paint", "пейнт"],
        "calculatorapp" | "calculator" | "calc" => &[
            "калькулятор",
            "калькуляторе",
            "калькулятора",
            "калькулятором",
            "calculator",
        ],
        "powershell" | "pwsh" | "cmd" | "windowsterminal" | "conhost" | "consent"
        | "credentialuibroker" | "evohime" | "logonui" => return false,
        _ => &[],
    };
    name.chars().count() >= 3 && words.any(|w| w == name || aliases.contains(&w))
}

#[cfg(not(windows))]
pub(crate) async fn capture(_: Value) -> Result<ChatImage, String> {
    Err("windows_required".into())
}

#[cfg(windows)]
pub(crate) async fn capture(target: Value) -> Result<ChatImage, String> {
    use base64::Engine;
    use std::sync::Arc;
    static SLOT: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let slot = SLOT
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| "desktop_capture_busy")?;
    let capture = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let bytes = native::snapshot(&target).ok_or("desktop_capture_unavailable")?;
        Ok::<_, String>(ChatImage {
            mime_type: "image/png".into(),
            data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), capture)
        .await
        .map_err(|_| "desktop_capture_timeout")?
        .map_err(|_| "desktop_capture_unavailable")?
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::{
        core::GUID,
        Win32::{
            Foundation::{HWND, RECT},
            Graphics::{Gdi::*, GdiPlus::*},
            Storage::Xps::PrintWindow,
            UI::{
                Shell::{
                    IStream_Read, IStream_Reset, IStream_Size, IUnknown_AtomicRelease,
                    SHCreateMemStream,
                },
                WindowsAndMessaging::*,
            },
        },
    };
    pub(super) fn snapshot(target: &Value) -> Option<Vec<u8>> {
        let hwnd = usize::from_str_radix(target["hwnd"].as_str()?, 16).ok()? as HWND;
        let mut rect = RECT::default();
        let mut pid = 0;
        let mut affinity = 0;
        // SAFETY: the handle came from Core's revalidated list. All out parameters
        // point to live local structures. Never capture the screen behind a window.
        unsafe {
            if hwnd.is_null()
                || GetWindowThreadProcessId(hwnd, &mut pid) == 0
                || target["pid"] != pid
                || IsIconic(hwnd) != 0
                || IsWindowVisible(hwnd) == 0
                || GetWindowRect(hwnd, &mut rect) == 0
                || GetWindowDisplayAffinity(hwnd, &mut affinity) == 0
                || affinity != 0
            {
                return None;
            }
            let w = rect.right.checked_sub(rect.left)?;
            let h = rect.bottom.checked_sub(rect.top)?;
            if !(1..=8192).contains(&w) || !(1..=8192).contains(&h) || w * h > 16_777_216 {
                return None;
            }
            let source = GetWindowDC(hwnd);
            if source.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(source);
            let bitmap = CreateCompatibleBitmap(source, w, h);
            ReleaseDC(hwnd, source);
            let mut result = None;
            if !dc.is_null() && !bitmap.is_null() {
                let previous = SelectObject(dc, bitmap);
                if !previous.is_null() {
                    let ok =
                        PatBlt(dc, 0, 0, w, h, BLACKNESS) != 0 && PrintWindow(hwnd, dc, 2) != 0;
                    SelectObject(dc, previous);
                    if ok {
                        result = png(bitmap);
                    }
                }
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            result
        }
    }

    fn png(bitmap: HBITMAP) -> Option<Vec<u8>> {
        let mut token = 0;
        let config = GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: 1,
            ..Default::default()
        };
        let encoder = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let mut image = null_mut();
        let mut result = None;
        // SAFETY: GDI+ borrows the bitmap until disposal. The stream and
        // image are released before shutdown, including on an encoding error.
        unsafe {
            if GdiplusStartup(&mut token, &config, null_mut()) != 0 {
                return None;
            }
            if GdipCreateBitmapFromHBITMAP(bitmap, null_mut(), &mut image) == 0 {
                let mut stream = SHCreateMemStream(null(), 0);
                if !stream.is_null() {
                    let mut len = 0;
                    if GdipSaveImageToStream(image.cast(), stream, &encoder, null()) == 0
                        && IStream_Size(stream, &mut len) == 0
                        && (8..=4 * 1024 * 1024).contains(&len)
                        && IStream_Reset(stream) == 0
                    {
                        let mut data = vec![0u8; len as usize];
                        if IStream_Read(stream, data.as_mut_ptr().cast(), len as u32) == 0
                            && data.starts_with(b"\x89PNG\r\n\x1a\n")
                        {
                            result = Some(data);
                        }
                    }
                    IUnknown_AtomicRelease(&mut stream);
                }
                GdipDisposeImage(image.cast());
            }
            GdiplusShutdown(token);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn listing_or_launch_alone_never_grants_input_or_capture() {
        let app = json!({"app":"Notepad"});
        assert!(!requested_operation("Открой Блокнот", "app_control", &app));
        assert!(!requested_operation("Открой Блокнот", "app_snapshot", &app));
        assert!(requested_operation(
            "Сделай снимок окна Блокнота",
            "app_snapshot",
            &app
        ));
        assert!(!requested_operation(
            "Сделай снимок окна Блокнота",
            "app_control",
            &app
        ));
        assert!(requested_operation(
            "Напечатай в Блокноте текст",
            "app_control",
            &app
        ));
        assert!(!requested_operation(
            "Напечатай в Блокноте текст без снимков",
            "app_snapshot",
            &app
        ));
    }

    #[test]
    fn desktop_scope_requires_named_application() {
        assert!(requested_app("Открой Блокнот", &json!({"app":"Notepad"})));
        assert!(requested_app("Открой Paint", &json!({"app":"mspaint"})));
        assert!(!requested_app("Открой Paint", &json!({"app":"chrome"})));
        assert!(!requested_app(
            "Открой Paint без PowerShell",
            &json!({"app":"powershell"})
        ));
    }
}
