$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = [System.Text.UTF8Encoding]::new($false)
try {
    $request = [Console]::In.ReadToEnd() | ConvertFrom-Json
    Add-Type -AssemblyName System.Drawing
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
    $null = [Windows.Globalization.Language, Windows.Globalization, ContentType=WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
        $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and
        $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
    } | Select-Object -First 1
    function Await-Operation($operation, $type) {
        $task = $asTask.MakeGenericMethod($type).Invoke($null, @($operation))
        $task.Wait()
        $task.Result
    }
    $bitmap = $null
    $memory = [System.IO.MemoryStream]::new()
    try {
        if ($request.mode -in @('window', 'passive')) {
            Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class LocalObservationWindow {
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
}
'@
            if ($request.mode -eq 'passive') {
                $handle = [IntPtr]([Convert]::ToInt64([string]$request.hwnd, 16))
                [uint32]$actualPid = 0
                $null = [LocalObservationWindow]::GetWindowThreadProcessId($handle, [ref]$actualPid)
                if ($actualPid -ne [uint32]$request.pid) { throw 'window_unavailable' }
                $process = Get-Process -Id $actualPid -ErrorAction Stop
                if ($process.StartTime.ToUniversalTime().ToFileTimeUtc().ToString() -ne [string]$request.started) { throw 'window_unavailable' }
            } else {
                if ([string]$request.process -notmatch '^[a-zA-Z0-9_-]+$') { throw 'window_unavailable' }
                $windows = @(Get-Process -Name ([string]$request.process) -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 })
                if ($windows.Count -ne 1) { throw 'window_unavailable' }
                $handle = $windows[0].MainWindowHandle
            }
            if ([LocalObservationWindow]::IsIconic($handle)) { throw 'window_minimized' }
            $rect = [LocalObservationWindow+Rect]::new()
            if (-not [LocalObservationWindow]::GetWindowRect($handle, [ref]$rect)) { throw 'window_unavailable' }
            $width = $rect.Right - $rect.Left
            $height = $rect.Bottom - $rect.Top
            if ($width -lt 100 -or $height -lt 100 -or $width -gt 8192 -or $height -gt 8192) { throw 'window_unavailable' }
            $bitmap = [System.Drawing.Bitmap]::new($width, $height)
            $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
            try {
                $dc = $graphics.GetHdc()
                try { $ok = [LocalObservationWindow]::PrintWindow($handle, $dc, 0) }
                finally { $graphics.ReleaseHdc($dc) }
                if (-not $ok) { throw 'capture_unavailable' }
            } finally { $graphics.Dispose() }
            $colors = [System.Collections.Generic.HashSet[int]]::new()
            for ($y = 0; $y -lt 8; $y++) {
                for ($x = 0; $x -lt 8; $x++) {
                    $null = $colors.Add($bitmap.GetPixel([int](($width - 1) * $x / 7), [int](($height - 1) * $y / 7)).ToArgb())
                }
            }
            if ($colors.Count -lt 3) { throw 'capture_unavailable' }
        } else {
            try { $file = [System.IO.File]::Open([string]$request.path, 'Open', 'Read', 'Read') }
            catch { throw 'incomplete_file' }
            try {
                if ($file.Length -lt 12) { throw 'incomplete_file' }
                $file.Position = $file.Length - 2
                $tail = @($file.ReadByte(), $file.ReadByte())
                $file.Position = 0
                $first = $file.ReadByte()
                $file.Position = 0
                if ($first -eq 255 -and ($tail[0] -ne 255 -or $tail[1] -ne 217)) { throw 'incomplete_file' }
                if ($first -eq 137) {
                    $file.Position = $file.Length - 12
                    $end = [byte[]]::new(12)
                    $null = $file.Read($end, 0, 12)
                    if ([System.Text.Encoding]::ASCII.GetString($end, 4, 4) -ne 'IEND') { throw 'incomplete_file' }
                    $file.Position = 0
                }
                try { $bitmap = [System.Drawing.Bitmap]::new($file) }
                catch { throw 'unreadable_file' }
                $bitmap.Save($memory, [System.Drawing.Imaging.ImageFormat]::Png)
            } finally { $file.Dispose() }
        }
        if ($request.mode -in @('window', 'passive')) { $bitmap.Save($memory, [System.Drawing.Imaging.ImageFormat]::Png) }
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try { $hash = [BitConverter]::ToString($sha.ComputeHash($memory.ToArray())).Replace('-', '') }
        finally { $sha.Dispose() }
        $memory.Position = 0
        $stream = [System.IO.WindowsRuntimeStreamExtensions]::AsRandomAccessStream($memory)
        $decoder = Await-Operation ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $software = Await-Operation ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
        $software = [Windows.Graphics.Imaging.SoftwareBitmap]::Convert($software, [Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8)
        $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
        if ($null -eq $engine) { throw 'ocr_language_unavailable' }
        $result = Await-Operation ($engine.RecognizeAsync($software)) ([Windows.Media.Ocr.OcrResult])
        @{ hash = $hash; lines = @($result.Lines | ForEach-Object { $_.Text }); error = '' } | ConvertTo-Json -Compress -Depth 4
    } finally {
        if ($null -ne $bitmap) { $bitmap.Dispose() }
        $memory.Dispose()
    }
} catch {
    $message = $_.Exception.Message
    $code = 'recognition_unavailable'
    foreach ($known in @('window_unavailable','window_minimized','capture_unavailable','ocr_language_unavailable','incomplete_file','unreadable_file')) {
        if ($message.Contains($known)) { $code = $known; break }
    }
    @{ error = $code } | ConvertTo-Json -Compress
}
